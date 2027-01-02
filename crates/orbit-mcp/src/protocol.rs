use std::fmt;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::backend::{
    FileReadRequest, FileWriteRequest, ForwardCreateRequest, ForwardIdRequest, ForwardListRequest,
    ListHostsRequest, ListSessionsRequest, LocalProxyRequest, McpBackend, McpBackendError,
    TerminalPollRequest, TerminalStartRequest, TerminalStopRequest,
};
use crate::policy::{
    McpAccessLevel, McpAuditEvent, McpAuditOutcome, McpAuditSink, McpAuthorizationRequest,
    McpAuthorizer, McpRisk,
};

pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const JSONRPC_PARSE_ERROR: i64 = -32_700;
const JSONRPC_INVALID_REQUEST: i64 = -32_600;
const JSONRPC_METHOD_NOT_FOUND: i64 = -32_601;
const JSONRPC_INVALID_PARAMS: i64 = -32_602;
const DEFAULT_MAX_REQUEST_BYTES: usize = 1024 * 1024;
const DEFAULT_MAX_TOOL_OUTPUT_BYTES: usize = 256 * 1024;
const DEFAULT_MAX_CHUNK_BYTES: u32 = 64 * 1024;
const MAX_IDENTIFIER_CHARS: usize = 128;
const MAX_PATH_CHARS: usize = 4096;
const MAX_COMMAND_BYTES: usize = 64 * 1024;
const MAX_FORWARD_NAME_CHARS: usize = 128;

#[derive(Clone)]
pub struct McpServerConfig {
    pub server_name: String,
    pub server_version: String,
    pub access_level: McpAccessLevel,
    pub max_request_bytes: usize,
    pub max_tool_output_bytes: usize,
    pub max_chunk_bytes: u32,
    pub authorizer: Option<Arc<dyn McpAuthorizer>>,
    pub audit: Option<Arc<dyn McpAuditSink>>,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            server_name: "orbitdesk-mcp".to_owned(),
            server_version: env!("CARGO_PKG_VERSION").to_owned(),
            access_level: McpAccessLevel::Observe,
            max_request_bytes: DEFAULT_MAX_REQUEST_BYTES,
            max_tool_output_bytes: DEFAULT_MAX_TOOL_OUTPUT_BYTES,
            max_chunk_bytes: DEFAULT_MAX_CHUNK_BYTES,
            authorizer: None,
            audit: None,
        }
    }
}

impl fmt::Debug for McpServerConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("McpServerConfig")
            .field("server_name", &self.server_name)
            .field("server_version", &self.server_version)
            .field("access_level", &self.access_level)
            .field("max_request_bytes", &self.max_request_bytes)
            .field("max_tool_output_bytes", &self.max_tool_output_bytes)
            .field("max_chunk_bytes", &self.max_chunk_bytes)
            .field(
                "authorizer",
                &self.authorizer.as_ref().map(|_| "[CONFIGURED]"),
            )
            .field("audit", &self.audit.as_ref().map(|_| "[CONFIGURED]"))
            .finish()
    }
}

impl McpServerConfig {
    pub fn validate(&self) -> Result<(), McpBackendError> {
        if self.server_name.trim().is_empty() || self.server_name.chars().count() > 128 {
            return Err(McpBackendError::invalid_argument("invalid server name"));
        }
        if self.server_version.trim().is_empty() || self.server_version.chars().count() > 64 {
            return Err(McpBackendError::invalid_argument("invalid server version"));
        }
        if self.max_request_bytes == 0
            || self.max_tool_output_bytes == 0
            || self.max_chunk_bytes == 0
        {
            return Err(McpBackendError::invalid_argument(
                "MCP size limits must be positive",
            ));
        }
        if u64::from(self.max_chunk_bytes)
            > u64::try_from(self.max_tool_output_bytes).unwrap_or(u64::MAX)
        {
            return Err(McpBackendError::invalid_argument(
                "max_chunk_bytes cannot exceed max_tool_output_bytes",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpTransportError {
    TooLarge,
    Parse,
}

#[derive(Debug, Clone, PartialEq)]
pub struct McpDispatch {
    pub response: Option<Value>,
    pub transport_error: Option<McpTransportError>,
}

pub struct McpProcessor {
    backend: Arc<dyn McpBackend>,
    config: McpServerConfig,
    tools: Vec<ToolSpec>,
}

struct ToolSpec {
    name: &'static str,
    description: &'static str,
    risk: McpRisk,
    input_schema: Value,
}

enum ToolRequest {
    ListHosts(ListHostsRequest),
    ListSessions(ListSessionsRequest),
    TerminalStart(TerminalStartRequest),
    TerminalPoll(TerminalPollRequest),
    TerminalStop(TerminalStopRequest),
    ForwardList(ForwardListRequest),
    ForwardCreate(ForwardCreateRequest),
    ForwardStart(ForwardIdRequest),
    ForwardStop(ForwardIdRequest),
    ForwardRemove(ForwardIdRequest),
    ReadFile(FileReadRequest),
    WriteFile(FileWriteRequest),
    LocalProxyStatus(LocalProxyRequest),
    LocalProxyTest(LocalProxyRequest),
    LocalProxyStart(LocalProxyRequest),
    LocalProxyStop(LocalProxyRequest),
}

struct RpcFailure {
    code: i64,
    message: String,
}

impl RpcFailure {
    fn invalid_params(message: impl Into<String>) -> Self {
        Self {
            code: JSONRPC_INVALID_PARAMS,
            message: message.into(),
        }
    }

    fn invalid_request(message: impl Into<String>) -> Self {
        Self {
            code: JSONRPC_INVALID_REQUEST,
            message: message.into(),
        }
    }
}

impl McpProcessor {
    pub fn new(
        backend: Arc<dyn McpBackend>,
        config: McpServerConfig,
    ) -> Result<Self, McpBackendError> {
        config.validate()?;
        Ok(Self {
            backend,
            config,
            tools: tool_specs(),
        })
    }

    pub fn config(&self) -> &McpServerConfig {
        &self.config
    }

    pub async fn shutdown(&self) {
        self.backend.shutdown().await;
    }

    pub async fn dispatch_bytes(&self, input: &[u8]) -> McpDispatch {
        if input.len() > self.config.max_request_bytes {
            return self.too_large_dispatch();
        }
        let message = match serde_json::from_slice::<Value>(input) {
            Ok(message) => message,
            Err(_) => {
                return McpDispatch {
                    response: Some(error_response(
                        Value::Null,
                        JSONRPC_PARSE_ERROR,
                        "Parse error",
                    )),
                    transport_error: Some(McpTransportError::Parse),
                };
            }
        };
        McpDispatch {
            response: self.dispatch_value(message).await,
            transport_error: None,
        }
    }

    pub fn too_large_dispatch(&self) -> McpDispatch {
        McpDispatch {
            response: Some(error_response(
                Value::Null,
                JSONRPC_INVALID_REQUEST,
                "Request exceeds size limit",
            )),
            transport_error: Some(McpTransportError::TooLarge),
        }
    }

    pub async fn dispatch_value(&self, message: Value) -> Option<Value> {
        let Value::Object(object) = message else {
            return Some(error_response(
                Value::Null,
                JSONRPC_INVALID_REQUEST,
                "Batch requests and non-object messages are not supported",
            ));
        };
        let has_id = object.contains_key("id");
        let id = object.get("id").cloned();
        if !has_id {
            if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
                return None;
            }
            let method = object.get("method").and_then(Value::as_str)?;
            if method == "notifications/initialized" || method.starts_with("notifications/") {
                return None;
            }
            return None;
        }

        let Some(id) = id else {
            return Some(error_response(
                Value::Null,
                JSONRPC_INVALID_REQUEST,
                "Invalid request id",
            ));
        };
        if !valid_id(&id) {
            return Some(error_response(
                Value::Null,
                JSONRPC_INVALID_REQUEST,
                "Invalid request id",
            ));
        }
        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Some(error_response(
                Value::Null,
                JSONRPC_INVALID_REQUEST,
                "jsonrpc must be 2.0",
            ));
        }
        let Some(method) = object.get("method").and_then(Value::as_str) else {
            return Some(error_response(
                Value::Null,
                JSONRPC_INVALID_REQUEST,
                "method must be a string",
            ));
        };
        if method.is_empty() || method.len() > 128 || method.contains('\0') {
            return Some(error_response(
                Value::Null,
                JSONRPC_INVALID_REQUEST,
                "Invalid method",
            ));
        }
        let params = object.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            "initialize" => self.handle_initialize(&params),
            "notifications/initialized" => Err(RpcFailure::invalid_request(
                "Initialized notification must not include an id",
            )),
            "ping" => self.handle_empty_params(&params, json!({})),
            "tools/list" => self.handle_tools_list(&params),
            "tools/call" => self.handle_tools_call(&params).await,
            _ => Err(RpcFailure {
                code: JSONRPC_METHOD_NOT_FOUND,
                message: "Method not found".to_owned(),
            }),
        };
        Some(match result {
            Ok(result) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result,
            }),
            Err(failure) => error_response(id, failure.code, &failure.message),
        })
    }

    fn handle_initialize(&self, params: &Value) -> Result<Value, RpcFailure> {
        let object = params_object(params)?;
        let requested = object
            .get("protocolVersion")
            .and_then(Value::as_str)
            .filter(|version| !version.trim().is_empty() && version.len() <= 64)
            .ok_or_else(|| RpcFailure::invalid_params("protocolVersion is required"))?;
        let version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
            requested
        } else {
            MCP_PROTOCOL_VERSION
        };
        Ok(json!({
            "protocolVersion": version,
            "capabilities": {
                "tools": { "listChanged": false }
            },
            "serverInfo": {
                "name": &self.config.server_name,
                "version": &self.config.server_version,
            },
        }))
    }

    fn handle_empty_params(&self, params: &Value, result: Value) -> Result<Value, RpcFailure> {
        match params {
            Value::Null => Ok(result),
            Value::Object(object) if object.is_empty() => Ok(result),
            _ => Err(RpcFailure::invalid_params(
                "params must be absent, null, or an empty object",
            )),
        }
    }

    fn handle_tools_list(&self, params: &Value) -> Result<Value, RpcFailure> {
        self.handle_empty_params(
            params,
            json!({
                "tools": self.tools.iter().map(tool_json).collect::<Vec<_>>(),
            }),
        )
    }

    async fn handle_tools_call(&self, params: &Value) -> Result<Value, RpcFailure> {
        let object = params_object(params)?;
        if object
            .keys()
            .any(|key| !matches!(key.as_str(), "name" | "arguments" | "_meta"))
        {
            return Err(RpcFailure::invalid_params("Unknown tools/call parameter"));
        }
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty() && name.len() <= 128)
            .ok_or_else(|| RpcFailure::invalid_params("Tool name is required"))?;
        let arguments = match object.get("arguments") {
            None | Some(Value::Null) => Value::Object(Map::new()),
            Some(Value::Object(arguments)) => Value::Object(arguments.clone()),
            Some(_) => return Err(RpcFailure::invalid_params("arguments must be an object")),
        };
        let spec = self
            .tools
            .iter()
            .find(|tool| tool.name == name)
            .ok_or_else(|| RpcFailure::invalid_params("Unknown tool"))?;
        let request = self
            .parse_tool_request(name, arguments.clone())
            .map_err(|_| RpcFailure::invalid_params(format!("Invalid arguments for {name}")))?;

        let authorization = self.authorize(spec, &arguments).await;
        if !authorization {
            return Ok(tool_text_result(
                "Tool call denied by access policy.",
                true,
                self.config.max_tool_output_bytes,
            ));
        }

        let result = self.call_backend(request).await;
        match result {
            Ok(value) => {
                self.audit(spec, McpAuditOutcome::Allowed, None).await;
                let secured = redact_json(value);
                let text = serde_json::to_string(&secured).unwrap_or_else(|_| "null".to_owned());
                Ok(tool_text_result(
                    text,
                    false,
                    self.config.max_tool_output_bytes,
                ))
            }
            Err(error) => {
                let code = redact_text(&error.code);
                let message = redact_text(&error.message);
                self.audit(spec, McpAuditOutcome::Failed, Some(&code)).await;
                Ok(tool_text_result(
                    format!("{code}: {message}"),
                    true,
                    self.config.max_tool_output_bytes,
                ))
            }
        }
    }

    async fn authorize(&self, spec: &ToolSpec, arguments: &Value) -> bool {
        match self.config.access_level {
            McpAccessLevel::Observe => {
                if spec.risk == McpRisk::ReadOnly {
                    true
                } else {
                    self.audit(spec, McpAuditOutcome::Denied, Some("OBSERVE_MODE"))
                        .await;
                    false
                }
            }
            McpAccessLevel::All => true,
            McpAccessLevel::Ask => {
                let Some(authorizer) = self.config.authorizer.as_ref() else {
                    self.audit(spec, McpAuditOutcome::Denied, Some("APPROVAL_REQUIRED"))
                        .await;
                    return false;
                };
                let request = McpAuthorizationRequest {
                    tool: spec.name.to_owned(),
                    risk: spec.risk,
                    arguments: arguments.clone(),
                };
                match authorizer.authorize(&request).await {
                    Ok(true) => true,
                    Ok(false) => {
                        self.audit(spec, McpAuditOutcome::Denied, Some("APPROVAL_DENIED"))
                            .await;
                        false
                    }
                    Err(error) => {
                        self.audit(
                            spec,
                            McpAuditOutcome::Denied,
                            Some(&redact_text(&error.code)),
                        )
                        .await;
                        false
                    }
                }
            }
        }
    }

    async fn audit(&self, spec: &ToolSpec, outcome: McpAuditOutcome, error_code: Option<&str>) {
        let Some(audit) = self.config.audit.as_ref() else {
            return;
        };
        let mut event = McpAuditEvent::new(spec.name, spec.risk, outcome);
        if let Some(code) = error_code {
            event = event.with_error_code(redact_text(code));
        }
        audit.record(event).await;
    }

    fn parse_tool_request(
        &self,
        name: &str,
        arguments: Value,
    ) -> Result<ToolRequest, McpBackendError> {
        match name {
            "list_hosts" => {
                let mut request: ListHostsRequest = decode(arguments)?;
                if let Some(group) = request.group.as_mut() {
                    let trimmed = group.trim();
                    if trimmed.chars().count() > 128 || trimmed.chars().any(char::is_control) {
                        return Err(McpBackendError::invalid_argument("group is invalid"));
                    }
                    *group = trimmed.to_owned();
                }
                Ok(ToolRequest::ListHosts(request))
            }
            "list_sessions" => {
                let request: ListSessionsRequest = decode(arguments)?;
                if let Some(host_id) = request.host_id.as_deref() {
                    validate_identifier("host_id", host_id)?;
                }
                Ok(ToolRequest::ListSessions(request))
            }
            "terminal_start" => {
                let request: TerminalStartRequest = decode(arguments)?;
                validate_identifier("host_id", &request.host_id)?;
                validate_command(&request.command)?;
                if let Some(cwd) = request.cwd.as_deref() {
                    validate_path("cwd", cwd)?;
                }
                Ok(ToolRequest::TerminalStart(request))
            }
            "terminal_poll" => {
                let mut request: TerminalPollRequest = decode(arguments)?;
                validate_identifier("task_id", &request.task_id)?;
                request.max_bytes =
                    Some(clamp_chunk(request.max_bytes, self.config.max_chunk_bytes)?);
                Ok(ToolRequest::TerminalPoll(request))
            }
            "terminal_stop" => {
                let request: TerminalStopRequest = decode(arguments)?;
                validate_identifier("task_id", &request.task_id)?;
                Ok(ToolRequest::TerminalStop(request))
            }
            "forward_list" => {
                let request: ForwardListRequest = decode(arguments)?;
                if let Some(host_id) = request.host_id.as_deref() {
                    validate_identifier("host_id", host_id)?;
                }
                Ok(ToolRequest::ForwardList(request))
            }
            "forward_create" => {
                let mut request: ForwardCreateRequest = decode(arguments)?;
                validate_identifier("host_id", &request.host_id)?;
                if let Some(name) = request.name.as_mut() {
                    *name = validate_text("name", name.trim(), MAX_FORWARD_NAME_CHARS)?;
                }
                if let Some(listen_host) = request.listen_host.as_mut() {
                    *listen_host = validate_host_text("listen_host", listen_host)?;
                }
                request.target_host = validate_host_text("target_host", &request.target_host)?;
                if request.target_port == 0 {
                    return Err(McpBackendError::invalid_argument(
                        "target_port must be non-zero",
                    ));
                }
                Ok(ToolRequest::ForwardCreate(request))
            }
            "forward_start" | "forward_stop" | "forward_remove" => {
                let request: ForwardIdRequest = decode(arguments)?;
                validate_identifier("forward_id", &request.forward_id)?;
                Ok(match name {
                    "forward_start" => ToolRequest::ForwardStart(request),
                    "forward_stop" => ToolRequest::ForwardStop(request),
                    _ => ToolRequest::ForwardRemove(request),
                })
            }
            "read_file" => {
                let mut request: FileReadRequest = decode(arguments)?;
                validate_identifier("host_id", &request.host_id)?;
                validate_path("path", &request.path)?;
                request.max_bytes =
                    Some(clamp_chunk(request.max_bytes, self.config.max_chunk_bytes)?);
                Ok(ToolRequest::ReadFile(request))
            }
            "write_file" => {
                let request: FileWriteRequest = decode(arguments)?;
                validate_identifier("host_id", &request.host_id)?;
                validate_path("path", &request.path)?;
                if request.content.len() > self.config.max_request_bytes {
                    return Err(McpBackendError::invalid_argument(
                        "content exceeds request limit",
                    ));
                }
                if let Some(revision) = request.expected_revision.as_deref()
                    && revision.len() > 128
                {
                    return Err(McpBackendError::invalid_argument(
                        "expected_revision is too long",
                    ));
                }
                Ok(ToolRequest::WriteFile(request))
            }
            "local_proxy_status" | "local_proxy_test" | "local_proxy_start"
            | "local_proxy_stop" => {
                let request: LocalProxyRequest = decode(arguments)?;
                validate_identifier("host_id", &request.host_id)?;
                if request.remote_port == Some(0) {
                    return Err(McpBackendError::invalid_argument(
                        "remote_port must be non-zero",
                    ));
                }
                Ok(match name {
                    "local_proxy_status" => ToolRequest::LocalProxyStatus(request),
                    "local_proxy_test" => ToolRequest::LocalProxyTest(request),
                    "local_proxy_start" => ToolRequest::LocalProxyStart(request),
                    _ => ToolRequest::LocalProxyStop(request),
                })
            }
            _ => Err(McpBackendError::unsupported(name)),
        }
    }

    async fn call_backend(&self, request: ToolRequest) -> Result<Value, McpBackendError> {
        match request {
            ToolRequest::ListHosts(request) => self.backend.list_hosts(request).await,
            ToolRequest::ListSessions(request) => self.backend.list_sessions(request).await,
            ToolRequest::TerminalStart(request) => self.backend.terminal_start(request).await,
            ToolRequest::TerminalPoll(request) => self.backend.terminal_poll(request).await,
            ToolRequest::TerminalStop(request) => self.backend.terminal_stop(request).await,
            ToolRequest::ForwardList(request) => self.backend.forward_list(request).await,
            ToolRequest::ForwardCreate(request) => self.backend.forward_create(request).await,
            ToolRequest::ForwardStart(request) => self.backend.forward_start(request).await,
            ToolRequest::ForwardStop(request) => self.backend.forward_stop(request).await,
            ToolRequest::ForwardRemove(request) => self.backend.forward_remove(request).await,
            ToolRequest::ReadFile(request) => self.backend.read_file(request).await,
            ToolRequest::WriteFile(request) => self.backend.write_file(request).await,
            ToolRequest::LocalProxyStatus(request) => {
                self.backend.local_proxy_status(request).await
            }
            ToolRequest::LocalProxyTest(request) => self.backend.local_proxy_test(request).await,
            ToolRequest::LocalProxyStart(request) => self.backend.local_proxy_start(request).await,
            ToolRequest::LocalProxyStop(request) => self.backend.local_proxy_stop(request).await,
        }
    }
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, McpBackendError> {
    serde_json::from_value(value)
        .map_err(|_| McpBackendError::invalid_argument("invalid tool arguments"))
}

fn params_object(params: &Value) -> Result<&Map<String, Value>, RpcFailure> {
    match params {
        Value::Object(object) => Ok(object),
        _ => Err(RpcFailure::invalid_params("params must be an object")),
    }
}

fn valid_id(id: &Value) -> bool {
    match id {
        Value::String(value) => {
            !value.is_empty()
                && value.chars().count() <= 128
                && !value.chars().any(char::is_control)
        }
        Value::Number(value) => value.is_i64() || value.is_u64(),
        _ => false,
    }
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": redact_text(message),
        }
    })
}

fn tool_text_result(text: impl AsRef<str>, is_error: bool, max_bytes: usize) -> Value {
    json!({
        "content": [{
            "type": "text",
            "text": sanitize_output(text.as_ref(), max_bytes),
        }],
        "isError": is_error,
    })
}

fn sanitize_output(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let suffix = "\n...[truncated]";
    if max_bytes <= suffix.len() {
        let mut end = max_bytes;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        return text[..end].to_owned();
    }
    let mut end = max_bytes - suffix.len();
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{}", &text[..end], suffix)
}

fn redact_json(value: Value) -> Value {
    match value {
        Value::Object(object) => Value::Object(
            object
                .into_iter()
                .map(|(key, value)| {
                    let redacted = if sensitive_key(&key) {
                        Value::String("[REDACTED]".to_owned())
                    } else {
                        redact_json(value)
                    };
                    (key, redacted)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(redact_json).collect()),
        other => other,
    }
}

fn sensitive_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "passphrase",
        "secret",
        "token",
        "api_key",
        "apikey",
        "authorization",
        "private_key",
        "privatekey",
        "credential",
    ]
    .iter()
    .any(|needle| key.contains(needle))
}

fn redact_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for (line_index, line) in text.lines().enumerate() {
        if line_index > 0 {
            output.push('\n');
        }
        let line = redact_path_tokens(line);
        let lower = line.to_ascii_lowercase();
        let mut redact_from = None;
        for needle in [
            "authorization",
            "password",
            "passwd",
            "passphrase",
            "api_key",
            "apikey",
            "secret",
            "token",
            "private_key",
        ] {
            if let Some(index) = lower.find(needle) {
                redact_from = Some(redact_from.map_or(index, |current: usize| current.min(index)));
            }
        }
        if let Some(index) = redact_from {
            let prefix = &line[..index];
            let tail = &line[index..];
            let separator = tail.find(['=', ':']).map(|offset| offset + 1);
            if let Some(separator) = separator {
                let remainder = &tail[separator..];
                let value_end = remainder
                    .char_indices()
                    .find(|(_, character)| matches!(character, ',' | ';' | '\r'))
                    .map_or(remainder.len(), |(offset, _)| offset);
                output.push_str(prefix);
                output.push_str(&tail[..separator]);
                output.push_str(" [REDACTED]");
                output.push_str(&remainder[value_end..]);
                continue;
            }
        }
        if let Some(index) = lower.find("bearer ") {
            output.push_str(&line[..index + 7]);
            output.push_str("[REDACTED]");
        } else {
            output.push_str(&line);
        }
    }
    if text.ends_with('\n') {
        output.push('\n');
    }
    output
}

fn redact_path_tokens(line: &str) -> String {
    let mut output = String::with_capacity(line.len());
    for token in line.split_inclusive(char::is_whitespace) {
        let content_end = token.find(char::is_whitespace).unwrap_or(token.len());
        let (content, whitespace) = token.split_at(content_end);
        let trimmed = content.trim_matches(['"', '\'', '(', ')', '[', ']']);
        let looks_like_path = trimmed.starts_with('/')
            || trimmed.starts_with("~/")
            || trimmed.starts_with("./")
            || trimmed.starts_with("../")
            || trimmed.starts_with("\\\\")
            || (trimmed.len() >= 3
                && trimmed.as_bytes()[0].is_ascii_alphabetic()
                && trimmed.as_bytes()[1] == b':'
                && matches!(trimmed.as_bytes()[2], b'/' | b'\\'));
        if looks_like_path {
            output.push_str(&content.replace(trimmed, "[REDACTED]"));
        } else {
            output.push_str(content);
        }
        output.push_str(whitespace);
    }
    output
}

fn validate_text(label: &str, value: &str, max_chars: usize) -> Result<String, McpBackendError> {
    if value.is_empty() || value.chars().count() > max_chars || value.chars().any(char::is_control)
    {
        return Err(McpBackendError::invalid_argument(format!(
            "{label} is invalid"
        )));
    }
    Ok(value.to_owned())
}

fn validate_identifier(label: &str, value: &str) -> Result<(), McpBackendError> {
    let trimmed = value.trim();
    if trimmed != value
        || trimmed.is_empty()
        || trimmed.chars().count() > MAX_IDENTIFIER_CHARS
        || trimmed
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(McpBackendError::invalid_argument(format!(
            "{label} is invalid"
        )));
    }
    Ok(())
}

fn validate_host_text(label: &str, value: &str) -> Result<String, McpBackendError> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > 255
        || trimmed
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(McpBackendError::invalid_argument(format!(
            "{label} is invalid"
        )));
    }
    Ok(trimmed.to_owned())
}

fn validate_command(command: &str) -> Result<(), McpBackendError> {
    if command.trim().is_empty() || command.len() > MAX_COMMAND_BYTES || command.contains('\0') {
        return Err(McpBackendError::invalid_argument("command is invalid"));
    }
    Ok(())
}

fn validate_path(label: &str, path: &str) -> Result<(), McpBackendError> {
    if path.trim().is_empty()
        || path.chars().count() > MAX_PATH_CHARS
        || path.chars().any(char::is_control)
        || path.split(['/', '\\']).any(|part| part == "..")
    {
        return Err(McpBackendError::invalid_argument(format!(
            "{label} is invalid"
        )));
    }
    Ok(())
}

fn clamp_chunk(value: Option<u32>, limit: u32) -> Result<u32, McpBackendError> {
    match value {
        Some(0) => Err(McpBackendError::invalid_argument(
            "max_bytes must be positive",
        )),
        Some(value) => Ok(value.min(limit)),
        None => Ok(limit),
    }
}

fn tool_json(tool: &ToolSpec) -> Value {
    let read_only = tool.risk == McpRisk::ReadOnly;
    let destructive = tool.risk == McpRisk::Destructive;
    json!({
        "name": tool.name,
        "description": tool.description,
        "inputSchema": &tool.input_schema,
        "annotations": {
            "readOnlyHint": read_only,
            "destructiveHint": destructive,
        }
    })
}

fn tool_specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "list_hosts",
            description: "List saved hosts authorized for the MCP session.",
            risk: McpRisk::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": { "group": { "type": "string" } },
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "list_sessions",
            description: "List open terminal sessions, optionally filtered by host.",
            risk: McpRisk::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": { "host_id": { "type": "string" } },
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "terminal_start",
            description: "Start a background terminal command on an authorized host.",
            risk: McpRisk::Write,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "host_id": { "type": "string" },
                    "command": { "type": "string" },
                    "cwd": { "type": "string" }
                },
                "required": ["host_id", "command"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "terminal_poll",
            description: "Read new output from a background terminal task by byte offset.",
            risk: McpRisk::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "offset": { "type": "integer", "minimum": 0 },
                    "max_bytes": { "type": "integer", "minimum": 1 }
                },
                "required": ["task_id"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "terminal_stop",
            description: "Stop a running background terminal task.",
            risk: McpRisk::Write,
            input_schema: json!({
                "type": "object",
                "properties": { "task_id": { "type": "string" } },
                "required": ["task_id"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "forward_list",
            description: "List saved local, remote, SOCKS, and HTTP CONNECT forward rules.",
            risk: McpRisk::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": { "host_id": { "type": "string" } },
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "forward_create",
            description: "Create a saved port-forward rule.",
            risk: McpRisk::Write,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "host_id": { "type": "string" },
                    "mode": {
                        "type": "string",
                        "enum": ["local", "remote", "socks5", "http_connect", "remote_socks5"]
                    },
                    "name": { "type": "string" },
                    "listen_host": { "type": "string" },
                    "listen_port": { "type": "integer", "minimum": 0, "maximum": 65535 },
                    "target_host": { "type": "string" },
                    "target_port": { "type": "integer", "minimum": 1, "maximum": 65535 }
                },
                "required": ["host_id", "mode", "target_host", "target_port"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "forward_start",
            description: "Start a saved port-forward rule.",
            risk: McpRisk::Write,
            input_schema: forward_id_schema(),
        },
        ToolSpec {
            name: "forward_stop",
            description: "Stop a running port-forward rule.",
            risk: McpRisk::Write,
            input_schema: forward_id_schema(),
        },
        ToolSpec {
            name: "forward_remove",
            description: "Remove a saved port-forward rule.",
            risk: McpRisk::Destructive,
            input_schema: forward_id_schema(),
        },
        ToolSpec {
            name: "read_file",
            description: "Read a remote file from an authorized host using offsets.",
            risk: McpRisk::ReadOnly,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "host_id": { "type": "string" },
                    "path": { "type": "string" },
                    "offset": { "type": "integer", "minimum": 0 },
                    "max_bytes": { "type": "integer", "minimum": 1 }
                },
                "required": ["host_id", "path"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "write_file",
            description: "Write a remote file with optional revision checking.",
            risk: McpRisk::Write,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "host_id": { "type": "string" },
                    "path": { "type": "string" },
                    "content": { "type": "string" },
                    "create_parents": { "type": "boolean" },
                    "expected_revision": { "type": "string" }
                },
                "required": ["host_id", "path", "content"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "local_proxy_status",
            description: "Inspect the local proxy tunnel status for a host.",
            risk: McpRisk::ReadOnly,
            input_schema: local_proxy_schema(false),
        },
        ToolSpec {
            name: "local_proxy_test",
            description: "Test the local proxy tunnel for a host.",
            risk: McpRisk::ReadOnly,
            input_schema: local_proxy_schema(false),
        },
        ToolSpec {
            name: "local_proxy_start",
            description: "Start the loopback local proxy tunnel for a host.",
            risk: McpRisk::Write,
            input_schema: local_proxy_schema(true),
        },
        ToolSpec {
            name: "local_proxy_stop",
            description: "Stop the local proxy tunnel for a host.",
            risk: McpRisk::Write,
            input_schema: local_proxy_schema(false),
        },
    ]
}

fn forward_id_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "forward_id": { "type": "string" } },
        "required": ["forward_id"],
        "additionalProperties": false
    })
}

fn local_proxy_schema(include_port: bool) -> Value {
    if include_port {
        json!({
            "type": "object",
            "properties": {
                "host_id": { "type": "string" },
                "remote_port": { "type": "integer", "minimum": 1, "maximum": 65535 }
            },
            "required": ["host_id"],
            "additionalProperties": false
        })
    } else {
        json!({
            "type": "object",
            "properties": { "host_id": { "type": "string" } },
            "required": ["host_id"],
            "additionalProperties": false
        })
    }
}

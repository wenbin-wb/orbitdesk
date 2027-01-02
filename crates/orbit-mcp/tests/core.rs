use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use orbit_mcp::{
    FileReadRequest, ListHostsRequest, McpAccessLevel, McpAuditEvent, McpAuditOutcome,
    McpAuditSink, McpAuthorizationRequest, McpAuthorizer, McpBackend, McpBackendError,
    McpProcessor, McpServerConfig, MockMcpBackend,
};
use serde_json::{Value, json};

#[derive(Default)]
struct RecordingAudit {
    events: Mutex<Vec<McpAuditEvent>>,
}

#[async_trait]
impl McpAuditSink for RecordingAudit {
    async fn record(&self, event: McpAuditEvent) {
        self.events.lock().expect("audit lock").push(event);
    }
}

impl RecordingAudit {
    fn events(&self) -> Vec<McpAuditEvent> {
        self.events.lock().expect("audit lock").clone()
    }
}

struct TestAuthorizer {
    allow: AtomicBool,
    calls: AtomicUsize,
    last_tool: Mutex<Option<String>>,
}

impl TestAuthorizer {
    fn new(allow: bool) -> Self {
        Self {
            allow: AtomicBool::new(allow),
            calls: AtomicUsize::new(0),
            last_tool: Mutex::new(None),
        }
    }

    fn set_allow(&self, allow: bool) {
        self.allow.store(allow, Ordering::SeqCst);
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn last_tool(&self) -> Option<String> {
        self.last_tool.lock().expect("tool lock").clone()
    }
}

#[async_trait]
impl McpAuthorizer for TestAuthorizer {
    async fn authorize(&self, request: &McpAuthorizationRequest) -> Result<bool, McpBackendError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.last_tool.lock().expect("tool lock") = Some(request.tool.clone());
        Ok(self.allow.load(Ordering::SeqCst))
    }
}

fn request(id: Value, method: &str, params: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    })
}

fn tool_call(id: Value, name: &str, arguments: Value) -> Value {
    request(
        id,
        "tools/call",
        json!({
            "name": name,
            "arguments": arguments,
        }),
    )
}

fn result_text(response: &Value) -> (bool, String) {
    let result = &response["result"];
    (
        result["isError"].as_bool().expect("isError"),
        result["content"][0]["text"]
            .as_str()
            .expect("text")
            .to_owned(),
    )
}

#[tokio::test]
async fn protocol_core_enforces_lifecycle_ids_params_and_limits() {
    let backend = Arc::new(MockMcpBackend::new());
    let processor = McpProcessor::new(backend, McpServerConfig::default()).expect("processor");

    let initialize = processor
        .dispatch_value(request(
            json!(1),
            "initialize",
            json!({
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" }
            }),
        ))
        .await
        .expect("initialize response");
    assert_eq!(initialize["id"], 1);
    assert_eq!(
        initialize["result"]["protocolVersion"],
        orbit_mcp::MCP_PROTOCOL_VERSION
    );
    assert_eq!(
        initialize["result"]["capabilities"]["tools"]["listChanged"],
        false
    );
    assert!(
        processor
            .dispatch_value(json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            }))
            .await
            .is_none()
    );

    let ping = processor
        .dispatch_value(request(json!("ping-id"), "ping", Value::Null))
        .await
        .expect("ping");
    assert_eq!(ping["id"], "ping-id");
    assert_eq!(ping["result"], json!({}));

    let tools = processor
        .dispatch_value(request(json!(2), "tools/list", json!({})))
        .await
        .expect("tools");
    let listed = tools["result"]["tools"].as_array().expect("tools array");
    assert_eq!(listed.len(), 16);
    let names = listed
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect::<BTreeSet<_>>();
    for name in [
        "list_hosts",
        "list_sessions",
        "terminal_start",
        "terminal_poll",
        "terminal_stop",
        "forward_list",
        "forward_create",
        "forward_start",
        "forward_stop",
        "forward_remove",
        "read_file",
        "write_file",
        "local_proxy_status",
        "local_proxy_test",
        "local_proxy_start",
        "local_proxy_stop",
    ] {
        assert!(names.contains(name), "missing {name}");
    }
    let forward_remove = listed
        .iter()
        .find(|tool| tool["name"] == "forward_remove")
        .expect("remove tool");
    assert_eq!(forward_remove["annotations"]["destructiveHint"], true);

    let hosts = processor
        .dispatch_value(tool_call(
            json!(3),
            "list_hosts",
            json!({ "group": "prod" }),
        ))
        .await
        .expect("hosts");
    let (is_error, text) = result_text(&hosts);
    assert!(!is_error);
    let hosts: Value = serde_json::from_str(&text).expect("host JSON");
    assert_eq!(hosts["hosts"].as_array().expect("hosts").len(), 2);

    let unknown_method = processor
        .dispatch_value(request(json!(4), "unknown/method", json!({})))
        .await
        .expect("unknown method");
    assert_eq!(unknown_method["error"]["code"], -32601);
    assert_eq!(unknown_method["id"], 4);

    let unknown_tool = processor
        .dispatch_value(tool_call(json!(5), "not_a_tool", json!({})))
        .await
        .expect("unknown tool");
    assert_eq!(unknown_tool["error"]["code"], -32602);

    let invalid_args = processor
        .dispatch_value(tool_call(
            json!(6),
            "terminal_start",
            json!({ "host_id": "edge-01", "command": "uptime", "extra": true }),
        ))
        .await
        .expect("invalid args");
    assert_eq!(invalid_args["error"]["code"], -32602);

    let bad_params = processor
        .dispatch_value(request(json!(7), "ping", json!([])))
        .await
        .expect("bad params");
    assert_eq!(bad_params["error"]["code"], -32602);

    let bad_id = processor
        .dispatch_value(request(Value::Null, "ping", Value::Null))
        .await
        .expect("bad id");
    assert_eq!(bad_id["error"]["code"], -32600);
    assert!(bad_id["id"].is_null());

    let batch = processor
        .dispatch_value(json!([request(json!(8), "ping", Value::Null)]))
        .await
        .expect("batch");
    assert_eq!(batch["error"]["code"], -32600);

    let invalid_notification = processor
        .dispatch_value(json!({
            "jsonrpc": "2.0",
            "method": "options/initialized"
        }))
        .await;
    assert!(invalid_notification.is_none());

    let parse_error = processor.dispatch_bytes(b"{").await;
    assert_eq!(
        parse_error.transport_error,
        Some(orbit_mcp::McpTransportError::Parse)
    );
    assert_eq!(
        parse_error.response.expect("error")["error"]["code"],
        -32700
    );

    let limited = McpProcessor::new(
        Arc::new(MockMcpBackend::new()),
        McpServerConfig {
            max_request_bytes: 32,
            ..McpServerConfig::default()
        },
    )
    .expect("limited");
    let too_large = limited
        .dispatch_bytes(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#)
        .await;
    assert_eq!(
        too_large.transport_error,
        Some(orbit_mcp::McpTransportError::TooLarge)
    );
    assert_eq!(too_large.response.expect("error")["error"]["code"], -32600);
}

#[tokio::test]
async fn observe_ask_and_all_access_levels_gate_tools_and_audit() {
    let backend = Arc::new(MockMcpBackend::new());
    let audit = Arc::new(RecordingAudit::default());
    let observe = McpProcessor::new(
        backend.clone(),
        McpServerConfig {
            access_level: McpAccessLevel::Observe,
            audit: Some(audit.clone()),
            ..McpServerConfig::default()
        },
    )
    .expect("observe processor");
    let denied = observe
        .dispatch_value(tool_call(
            json!(1),
            "write_file",
            json!({
                "host_id": "edge-01",
                "path": "/tmp/observe.txt",
                "content": "must-not-write"
            }),
        ))
        .await
        .expect("observe call");
    let (is_error, text) = result_text(&denied);
    assert!(is_error);
    assert!(text.contains("denied"));
    let events = audit.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].tool, "write_file");
    assert_eq!(events[0].outcome, McpAuditOutcome::Denied);
    assert_eq!(events[0].error_code.as_deref(), Some("OBSERVE_MODE"));

    let authorizer = Arc::new(TestAuthorizer::new(true));
    let ask_audit = Arc::new(RecordingAudit::default());
    let ask = McpProcessor::new(
        backend.clone(),
        McpServerConfig {
            access_level: McpAccessLevel::Ask,
            authorizer: Some(authorizer.clone()),
            audit: Some(ask_audit.clone()),
            ..McpServerConfig::default()
        },
    )
    .expect("ask processor");
    let read_allowed = ask
        .dispatch_value(tool_call(json!(2), "list_hosts", json!({})))
        .await
        .expect("ask read");
    assert!(!result_text(&read_allowed).0);
    assert_eq!(authorizer.calls(), 1);
    assert_eq!(authorizer.last_tool().as_deref(), Some("list_hosts"));

    authorizer.set_allow(false);
    let write_denied = ask
        .dispatch_value(tool_call(
            json!(3),
            "write_file",
            json!({
                "host_id": "edge-01",
                "path": "/tmp/denied.txt",
                "content": "denied"
            }),
        ))
        .await
        .expect("ask denied");
    assert!(result_text(&write_denied).0);
    assert_eq!(authorizer.calls(), 2);
    assert_eq!(authorizer.last_tool().as_deref(), Some("write_file"));
    assert!(
        ask_audit
            .events()
            .iter()
            .any(|event| event.outcome == McpAuditOutcome::Denied
                && event.error_code.as_deref() == Some("APPROVAL_DENIED"))
    );

    authorizer.set_allow(true);
    let write_allowed = ask
        .dispatch_value(tool_call(
            json!(4),
            "write_file",
            json!({
                "host_id": "edge-01",
                "path": "/tmp/allowed.txt",
                "content": "approved"
            }),
        ))
        .await
        .expect("ask allowed");
    assert!(!result_text(&write_allowed).0);
    assert_eq!(authorizer.calls(), 3);
    let read_back = ask
        .dispatch_value(tool_call(
            json!(5),
            "read_file",
            json!({ "host_id": "edge-01", "path": "/tmp/allowed.txt" }),
        ))
        .await
        .expect("ask read back");
    let (_, text) = result_text(&read_back);
    assert!(text.contains("approved"));

    let all_audit = Arc::new(RecordingAudit::default());
    let all = McpProcessor::new(
        backend.clone(),
        McpServerConfig {
            access_level: McpAccessLevel::All,
            audit: Some(all_audit.clone()),
            ..McpServerConfig::default()
        },
    )
    .expect("all processor");
    let started = all
        .dispatch_value(tool_call(
            json!(10),
            "terminal_start",
            json!({ "host_id": "edge-01", "command": "printf test" }),
        ))
        .await
        .expect("terminal start");
    let (_, started_text) = result_text(&started);
    let started: Value = serde_json::from_str(&started_text).expect("start JSON");
    let task_id = started["task_id"].as_str().expect("task id");
    tokio::time::sleep(Duration::from_millis(55)).await;
    let polled = all
        .dispatch_value(tool_call(
            json!(11),
            "terminal_poll",
            json!({ "task_id": task_id, "offset": 0, "max_bytes": 24 }),
        ))
        .await
        .expect("poll");
    let (_, polled_text) = result_text(&polled);
    let polled: Value = serde_json::from_str(&polled_text).expect("poll JSON");
    assert!(polled["chunk"].as_str().expect("chunk").len() <= 24);
    assert!(polled["next_offset"].as_u64().expect("next") > 0);
    let stopped = all
        .dispatch_value(tool_call(
            json!(12),
            "terminal_stop",
            json!({ "task_id": task_id }),
        ))
        .await
        .expect("stop");
    assert!(!result_text(&stopped).0);
    assert_eq!(backend.running_task_count(), 0);

    let created = all
        .dispatch_value(tool_call(
            json!(13),
            "forward_create",
            json!({
                "host_id": "edge-01",
                "mode": "local",
                "target_host": "127.0.0.1",
                "target_port": 8080
            }),
        ))
        .await
        .expect("forward create");
    let (_, created_text) = result_text(&created);
    let created: Value = serde_json::from_str(&created_text).expect("forward JSON");
    let forward_id = created["forward_id"].as_str().expect("forward id");
    for (id, name, args) in [
        (14, "forward_start", json!({ "forward_id": forward_id })),
        (15, "forward_list", json!({ "host_id": "edge-01" })),
        (16, "forward_stop", json!({ "forward_id": forward_id })),
        (17, "forward_remove", json!({ "forward_id": forward_id })),
    ] {
        let response = all
            .dispatch_value(tool_call(json!(id), name, args))
            .await
            .expect("forward action");
        assert!(!result_text(&response).0, "{name} failed");
    }

    for (id, name, args) in [
        (18, "local_proxy_status", json!({ "host_id": "edge-01" })),
        (19, "local_proxy_test", json!({ "host_id": "edge-01" })),
        (
            20,
            "local_proxy_start",
            json!({ "host_id": "edge-01", "remote_port": 18080 }),
        ),
        (21, "local_proxy_stop", json!({ "host_id": "edge-01" })),
    ] {
        let response = all
            .dispatch_value(tool_call(json!(id), name, args))
            .await
            .expect("proxy action");
        assert!(!result_text(&response).0, "{name} failed");
    }
    assert!(
        all_audit
            .events()
            .iter()
            .any(|event| event.outcome == McpAuditOutcome::Allowed)
    );
    all.shutdown().await;
    assert_eq!(backend.running_task_count(), 0);
}

struct SensitiveBackend;

#[async_trait]
impl McpBackend for SensitiveBackend {
    async fn list_hosts(&self, _request: ListHostsRequest) -> Result<Value, McpBackendError> {
        Ok(json!({
            "api_key": "api-secret-123",
            "password": "password-secret-456",
            "authorization": "Bearer token-secret-789",
            "padding": "x".repeat(2048),
        }))
    }

    async fn read_file(&self, _request: FileReadRequest) -> Result<Value, McpBackendError> {
        Err(McpBackendError::new(
            "READ_FAILED",
            "password=password-secret-456 token=token-secret-789\n/srv/private-secret/file.txt",
        ))
    }
}

#[tokio::test]
async fn tool_outputs_are_redacted_truncated_and_errors_do_not_leak() {
    let processor = McpProcessor::new(
        Arc::new(SensitiveBackend),
        McpServerConfig {
            access_level: McpAccessLevel::All,
            max_tool_output_bytes: 160,
            max_chunk_bytes: 64,
            ..McpServerConfig::default()
        },
    )
    .expect("processor");
    let listed = processor
        .dispatch_value(tool_call(json!(1), "list_hosts", json!({})))
        .await
        .expect("list");
    let (is_error, text) = result_text(&listed);
    assert!(!is_error);
    assert!(text.len() <= 160);
    assert!(text.contains("[REDACTED]"));
    for secret in ["api-secret-123", "password-secret-456", "token-secret-789"] {
        assert!(!text.contains(secret), "leaked {secret}");
    }

    let failed = processor
        .dispatch_value(tool_call(
            json!(2),
            "read_file",
            json!({ "host_id": "edge-01", "path": "/tmp/test" }),
        ))
        .await
        .expect("read failure");
    let (is_error, text) = result_text(&failed);
    assert!(is_error);
    assert!(text.len() <= 160);
    assert!(!text.contains("password-secret-456"));
    assert!(!text.contains("token-secret-789"));
    assert!(!text.contains("/srv/private-secret/file.txt"));
    assert!(text.contains("[REDACTED]"));
}

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use orbit_mcp::{
    McpAccessLevel, McpAuthorizationRequest, McpAuthorizer, McpBackendError, McpHttpConfig,
    McpHttpServer, McpProcessor, McpServerConfig, MockMcpBackend,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "test-bearer-token-0123456789abcdef";

struct HttpAuthorizer {
    allow: AtomicBool,
    calls: AtomicUsize,
}

impl HttpAuthorizer {
    fn new(allow: bool) -> Self {
        Self {
            allow: AtomicBool::new(allow),
            calls: AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl McpAuthorizer for HttpAuthorizer {
    async fn authorize(&self, _request: &McpAuthorizationRequest) -> Result<bool, McpBackendError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.allow.load(Ordering::SeqCst))
    }
}

struct RawResponse {
    status: u16,
    body: Vec<u8>,
}

async fn request(addr: SocketAddr, raw: Vec<u8>) -> RawResponse {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    tokio::time::timeout(Duration::from_secs(2), stream.write_all(&raw))
        .await
        .expect("write timeout")
        .expect("write");
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut bytes))
        .await
        .expect("read timeout")
        .expect("read");
    let split = bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("response headers");
    let head = std::str::from_utf8(&bytes[..split]).expect("response head");
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse::<u16>().ok())
        .expect("status");
    RawResponse {
        status,
        body: bytes[split + 4..].to_vec(),
    }
}

fn post_request(addr: SocketAddr, token: Option<&str>, body: &[u8]) -> Vec<u8> {
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(token) = token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    request.push_str("\r\n");
    let mut bytes = request.into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

fn request_body(id: u64, method: &str, params: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    }))
    .expect("request JSON")
}

fn tool_call(id: u64, name: &str, arguments: Value) -> Vec<u8> {
    request_body(
        id,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    )
}

fn response_json(response: &RawResponse) -> Value {
    serde_json::from_slice(&response.body).expect("response JSON")
}

fn tool_result(response: &RawResponse) -> (bool, String) {
    let json = response_json(response);
    (
        json["result"]["isError"].as_bool().expect("isError"),
        json["result"]["content"][0]["text"]
            .as_str()
            .expect("result text")
            .to_owned(),
    )
}

#[tokio::test]
async fn http_server_requires_loopback_opt_in_and_bearer_token() {
    let backend = Arc::new(MockMcpBackend::new());
    let processor = Arc::new(
        McpProcessor::new(
            backend.clone(),
            McpServerConfig {
                access_level: McpAccessLevel::Observe,
                max_request_bytes: 1024,
                max_tool_output_bytes: 256,
                max_chunk_bytes: 128,
                ..McpServerConfig::default()
            },
        )
        .expect("processor"),
    );
    let disabled = McpHttpConfig::default();
    assert!(!disabled.enabled);
    assert!(
        McpHttpServer::bind(processor.clone(), disabled)
            .await
            .is_err()
    );
    let non_loopback = McpHttpConfig {
        enabled: true,
        bind_addr: "0.0.0.0:0".parse().expect("addr"),
        bearer_token: TOKEN.to_owned(),
        ..McpHttpConfig::default()
    };
    assert!(
        McpHttpServer::bind(processor.clone(), non_loopback)
            .await
            .is_err()
    );

    let config = McpHttpConfig {
        enabled: true,
        bearer_token: TOKEN.to_owned(),
        ..McpHttpConfig::default()
    };
    assert!(!format!("{config:?}").contains(TOKEN));
    let server = McpHttpServer::bind(processor, config).await.expect("bind");
    let addr = server.local_addr().expect("addr");
    let cancel = CancellationToken::new();
    let task = tokio::spawn(server.serve(cancel.clone()));

    let health = request(
        addr,
        format!("GET /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").into_bytes(),
    )
    .await;
    assert_eq!(health.status, 200);
    assert_eq!(response_json(&health)["status"], "ok");

    let initialize = request_body(
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "http-test", "version": "1" }
        }),
    );
    let missing_token = request(addr, post_request(addr, None, &initialize)).await;
    assert_eq!(missing_token.status, 401);
    let wrong_token = request(addr, post_request(addr, Some("wrong-token"), &initialize)).await;
    assert_eq!(wrong_token.status, 401);

    let initialized = request(addr, post_request(addr, Some(TOKEN), &initialize)).await;
    assert_eq!(initialized.status, 200);
    assert_eq!(
        response_json(&initialized)["result"]["protocolVersion"],
        "2025-03-26"
    );
    let tools = request(
        addr,
        post_request(addr, Some(TOKEN), &request_body(2, "tools/list", json!({}))),
    )
    .await;
    assert_eq!(tools.status, 200);
    assert_eq!(
        response_json(&tools)["result"]["tools"]
            .as_array()
            .expect("tools")
            .len(),
        16
    );

    let observe_write = request(
        addr,
        post_request(
            addr,
            Some(TOKEN),
            &tool_call(
                3,
                "write_file",
                json!({
                    "host_id": "edge-01",
                    "path": "/tmp/http.txt",
                    "content": "blocked"
                }),
            ),
        ),
    )
    .await;
    assert_eq!(observe_write.status, 200);
    assert!(tool_result(&observe_write).0);

    let invalid_json = request(addr, post_request(addr, Some(TOKEN), b"{")).await;
    assert_eq!(invalid_json.status, 400);
    assert_eq!(response_json(&invalid_json)["error"]["code"], -32700);

    let oversized_body = vec![b'x'; 2048];
    let oversized = request(addr, post_request(addr, Some(TOKEN), &oversized_body)).await;
    assert_eq!(oversized.status, 413);

    let initialized_notification = request(
        addr,
        post_request(
            addr,
            Some(TOKEN),
            br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        ),
    )
    .await;
    assert_eq!(initialized_notification.status, 202);
    assert!(initialized_notification.body.is_empty());

    let evil_host = request(
        addr,
        b"GET /health HTTP/1.1\r\nHost: attacker.example\r\nConnection: close\r\n\r\n".to_vec(),
    )
    .await;
    assert_eq!(evil_host.status, 403);

    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("server shutdown timeout")
        .expect("server task")
        .expect("server result");
    assert_eq!(backend.running_task_count(), 0);
}

#[tokio::test]
async fn http_ask_mode_calls_authorizer_and_rejects_denied_tools() {
    let backend = Arc::new(MockMcpBackend::new());
    let authorizer = Arc::new(HttpAuthorizer::new(false));
    let processor = Arc::new(
        McpProcessor::new(
            backend.clone(),
            McpServerConfig {
                access_level: McpAccessLevel::Ask,
                authorizer: Some(authorizer.clone()),
                ..McpServerConfig::default()
            },
        )
        .expect("processor"),
    );
    let config = McpHttpConfig {
        enabled: true,
        bearer_token: TOKEN.to_owned(),
        ..McpHttpConfig::default()
    };
    let server = McpHttpServer::bind(processor, config).await.expect("bind");
    let addr = server.local_addr().expect("addr");
    let cancel = CancellationToken::new();
    let task = tokio::spawn(server.serve(cancel.clone()));

    let denied = request(
        addr,
        post_request(addr, Some(TOKEN), &tool_call(1, "list_hosts", json!({}))),
    )
    .await;
    assert_eq!(denied.status, 200);
    assert!(tool_result(&denied).0);
    assert_eq!(authorizer.calls.load(Ordering::SeqCst), 1);

    authorizer.allow.store(true, Ordering::SeqCst);
    let approved = request(
        addr,
        post_request(
            addr,
            Some(TOKEN),
            &tool_call(
                2,
                "write_file",
                json!({
                    "host_id": "edge-01",
                    "path": "/tmp/approved.txt",
                    "content": "yes"
                }),
            ),
        ),
    )
    .await;
    assert_eq!(approved.status, 200);
    assert!(!tool_result(&approved).0);
    assert_eq!(authorizer.calls.load(Ordering::SeqCst), 2);

    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("shutdown timeout")
        .expect("task")
        .expect("result");
}

use std::sync::Arc;
use std::time::Duration;

use orbit_mcp::{McpAccessLevel, McpProcessor, McpServerConfig, MockMcpBackend, serve_stdio};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

async fn read_message<R: AsyncBufReadExt + Unpin>(reader: &mut R) -> Value {
    let mut line = String::new();
    let read = tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
        .await
        .expect("response timeout")
        .expect("read response");
    assert!(read > 0, "unexpected EOF");
    serde_json::from_str(line.trim()).expect("response JSON")
}

#[tokio::test]
async fn ndjson_stdio_roundtrips_requests_notifications_errors_and_eof_cleanup() {
    let backend = Arc::new(MockMcpBackend::new());
    let processor = McpProcessor::new(
        backend.clone(),
        McpServerConfig {
            access_level: McpAccessLevel::All,
            max_request_bytes: 1024,
            max_tool_output_bytes: 512,
            max_chunk_bytes: 128,
            ..McpServerConfig::default()
        },
    )
    .expect("processor");
    let (server_stream, client_stream) = tokio::io::duplex(16 * 1024);
    let (server_reader, server_writer) = tokio::io::split(server_stream);
    let (client_reader, mut client_writer) = tokio::io::split(client_stream);
    let mut client_reader = BufReader::new(client_reader);
    let task = tokio::spawn(serve_stdio(
        Arc::new(processor),
        BufReader::new(server_reader),
        server_writer,
    ));

    client_writer
        .write_all(
            br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"stdio-test","version":"1"}}}
"#,
        )
        .await
        .expect("write initialize");
    client_writer.flush().await.expect("flush");
    let initialized = read_message(&mut client_reader).await;
    assert_eq!(initialized["id"], 1);
    assert_eq!(initialized["result"]["protocolVersion"], "2025-03-26");

    client_writer
        .write_all(
            br#"{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":42,"method":"ping"}
"#,
        )
        .await
        .expect("write notification and ping");
    client_writer.flush().await.expect("flush");
    let ping = read_message(&mut client_reader).await;
    assert_eq!(ping["id"], 42);
    assert_eq!(ping["result"], json!({}));

    client_writer
        .write_all(
            br#"{"jsonrpc":"2.0","id":"list","method":"tools/call","params":{"name":"list_hosts","arguments":{"group":""}}}
"#,
        )
        .await
        .expect("write tool call");
    client_writer.flush().await.expect("flush");
    let listed = read_message(&mut client_reader).await;
    assert_eq!(listed["id"], "list");
    assert_eq!(listed["result"]["isError"], false);
    let text = listed["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    let hosts: Value = serde_json::from_str(text).expect("tool JSON");
    assert_eq!(hosts["hosts"].as_array().expect("hosts").len(), 1);
    assert_eq!(hosts["hosts"][0]["id"], "local-01");

    let oversized = format!("{{\"padding\":\"{}\"}}\n", "x".repeat(1200));
    client_writer
        .write_all(oversized.as_bytes())
        .await
        .expect("write oversized");
    client_writer.flush().await.expect("flush");
    let too_large = read_message(&mut client_reader).await;
    assert_eq!(too_large["id"], Value::Null);
    assert_eq!(too_large["error"]["code"], -32600);

    client_writer
        .write_all(
            br#"{"jsonrpc":"2.0","id":99,"method":"tools/call","params":{"name":"terminal_start","arguments":{"host_id":"edge-01","command":"uptime"}}}
"#,
        )
        .await
        .expect("write after oversized");
    client_writer.flush().await.expect("flush");
    let started = read_message(&mut client_reader).await;
    assert_eq!(started["id"], 99);
    assert_eq!(started["result"]["isError"], false);
    assert_eq!(backend.running_task_count(), 1);

    client_writer.shutdown().await.expect("close stdio");
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("server EOF timeout")
        .expect("server task")
        .expect("serve result");
    assert_eq!(backend.running_task_count(), 0);
}

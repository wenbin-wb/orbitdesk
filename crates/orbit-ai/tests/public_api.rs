use orbit_ai::{
    AiProviderConfig, ChatMessage, ChatSession, ContextBudget, SseDecoder, ToolCall,
    ToolDefinition, fit_context,
};

#[test]
fn public_api_config_and_sse_smoke() {
    let config = AiProviderConfig::new("local", "Local", "http://127.0.0.1:1234/v1", "m")
        .with_api_key("secret")
        .with_header("X-Tenant", "test");
    let debug = format!("{config:?}");
    assert!(!debug.contains("secret"));
    assert!(debug.contains("[REDACTED]"));

    let mut decoder = SseDecoder::new();
    let frames = decoder
        .push(b"event: message\r\ndata: {\"x\":")
        .expect("partial");
    assert!(frames.is_empty());
    let frames = decoder.push(b"1}\r\n\r\n").expect("complete");
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].event.as_deref(), Some("message"));
    assert_eq!(frames[0].data, "{\"x\":1}");

    let messages = vec![ChatMessage::user("hello")];
    assert_eq!(
        fit_context(&messages, ContextBudget::new(10))
            .messages
            .len(),
        1
    );
    let session = ChatSession::new("m");
    assert!(
        session
            .to_markdown()
            .expect("markdown")
            .contains("# 新会话")
    );
    assert!(ToolCall::new("1", "read", serde_json::json!({})).is_ok());
    let _ = ToolDefinition::new("read", "Read", serde_json::json!({"type": "object"}))
        .expect("definition");
}

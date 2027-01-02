use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, Instant};

use orbit_domain::SecretString;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, RequestBuilder, Response, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::{AiError, AiResult};
use crate::session::{ChatMessage, ContextBudget, ContextFit, fit_context};
use crate::sse::{SseDecoder, StreamEvent, parse_stream_events};
use crate::tools::{ToolCall, ToolDefinition};

pub use crate::sse::TokenUsage;

const MIN_TIMEOUT_SECS: u64 = 1;
const MAX_TIMEOUT_SECS: u64 = 300;
const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_MODELS: usize = 500;

#[derive(Clone)]
pub struct AiProviderConfig {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub model: String,
    api_key: Option<SecretString>,
    pub headers: BTreeMap<String, String>,
    pub timeout_secs: u64,
    pub max_context_chars: usize,
}

impl fmt::Debug for AiProviderConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AiProviderConfig")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("header_names", &self.headers.keys().collect::<Vec<_>>())
            .field("timeout_secs", &self.timeout_secs)
            .field("max_context_chars", &self.max_context_chars)
            .finish()
    }
}

impl AiProviderConfig {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        base_url: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            base_url: base_url.into(),
            model: model.into(),
            api_key: None,
            headers: BTreeMap::new(),
            timeout_secs: 60,
            max_context_chars: crate::session::DEFAULT_CONTEXT_BUDGET_CHARS,
        }
    }

    pub fn with_api_key(mut self, api_key: impl Into<String>) -> Self {
        let api_key = api_key.into();
        self.api_key = (!api_key.is_empty()).then(|| SecretString::from(api_key));
        self
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(name.into(), value.into());
        self
    }

    pub fn with_timeout_secs(mut self, seconds: u64) -> Self {
        self.timeout_secs = seconds;
        self
    }

    pub fn with_max_context_chars(mut self, chars: usize) -> Self {
        self.max_context_chars = chars;
        self
    }

    pub fn has_api_key(&self) -> bool {
        self.api_key.as_ref().is_some_and(|key| !key.is_empty())
    }

    pub fn validate(&self) -> AiResult<Url> {
        if self.id.trim().is_empty() || self.id.chars().count() > 128 {
            return Err(AiError::InvalidConfig(
                "provider id must contain 1 to 128 characters".to_owned(),
            ));
        }
        if self.name.trim().is_empty() || self.name.chars().count() > 128 {
            return Err(AiError::InvalidConfig(
                "provider name must contain 1 to 128 characters".to_owned(),
            ));
        }
        if self.model.trim().is_empty() || self.model.chars().count() > 256 {
            return Err(AiError::InvalidConfig(
                "model must contain 1 to 256 characters".to_owned(),
            ));
        }
        if !(MIN_TIMEOUT_SECS..=MAX_TIMEOUT_SECS).contains(&self.timeout_secs) {
            return Err(AiError::InvalidConfig(format!(
                "timeout must be between {MIN_TIMEOUT_SECS} and {MAX_TIMEOUT_SECS} seconds"
            )));
        }
        if self.max_context_chars == 0 || self.max_context_chars > 2_000_000 {
            return Err(AiError::InvalidConfig(
                "max_context_chars must be between 1 and 2000000".to_owned(),
            ));
        }
        let base = self.base_url.trim().trim_end_matches('/');
        let url = Url::parse(base).map_err(|error| AiError::InvalidUrl(error.to_string()))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(AiError::InvalidUrl(
                "only http and https provider URLs are supported".to_owned(),
            ));
        }
        if url.host_str().is_none() {
            return Err(AiError::InvalidUrl("provider URL has no host".to_owned()));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(AiError::InvalidUrl(
                "provider URL must not contain embedded credentials".to_owned(),
            ));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(AiError::InvalidUrl(
                "provider URL must not contain a query string or fragment".to_owned(),
            ));
        }
        for (name, value) in &self.headers {
            let header_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| AiError::InvalidConfig(format!("invalid header name '{name}'")))?;
            if matches!(
                header_name.as_str(),
                "host" | "content-length" | "transfer-encoding" | "connection"
            ) {
                return Err(AiError::InvalidConfig(format!(
                    "header '{name}' is managed by the HTTP client"
                )));
            }
            HeaderValue::from_str(value).map_err(|_| {
                AiError::InvalidConfig(format!("invalid value for header '{name}'"))
            })?;
        }
        Ok(url)
    }

    fn normalized_base_url(&self) -> String {
        self.base_url.trim().trim_end_matches('/').to_owned()
    }

    pub fn api_key(&self) -> Option<&str> {
        self.api_key
            .as_ref()
            .filter(|key| !key.is_empty())
            .map(SecretString::expose)
    }
}

#[derive(Clone)]
pub struct AiClient {
    config: AiProviderConfig,
    http: Client,
}

impl fmt::Debug for AiClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AiClient")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl AiClient {
    pub fn new(config: AiProviderConfig) -> AiResult<Self> {
        config.validate()?;
        let timeout = Duration::from_secs(config.timeout_secs);
        let http = Client::builder()
            .timeout(timeout)
            .connect_timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self { config, http })
    }

    pub fn config(&self) -> &AiProviderConfig {
        &self.config
    }

    pub fn context_budget(&self) -> ContextBudget {
        ContextBudget::new(self.config.max_context_chars)
    }

    pub fn fit_messages(&self, messages: &[ChatMessage]) -> ContextFit {
        fit_context(messages, self.context_budget())
    }

    fn endpoint(&self, path: &str) -> String {
        format!(
            "{}/{}",
            self.config.normalized_base_url(),
            path.trim_start_matches('/')
        )
    }

    fn headers(&self, accept: &'static str) -> AiResult<HeaderMap> {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static(accept));
        let has_auth = self.config.headers.keys().any(|name| {
            name.eq_ignore_ascii_case("authorization") || name.eq_ignore_ascii_case("x-api-key")
        });
        if !has_auth && let Some(api_key) = self.config.api_key() {
            let value = HeaderValue::from_str(&format!("Bearer {api_key}")).map_err(|_| {
                AiError::InvalidConfig("API key contains invalid header characters".to_owned())
            })?;
            headers.insert(reqwest::header::AUTHORIZATION, value);
        }
        for (name, value) in &self.config.headers {
            let header_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| AiError::InvalidConfig(format!("invalid header name '{name}'")))?;
            let header_value = HeaderValue::from_str(value).map_err(|_| {
                AiError::InvalidConfig(format!("invalid value for header '{name}'"))
            })?;
            headers.insert(header_name, header_value);
        }
        Ok(headers)
    }

    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        accept: &'static str,
    ) -> AiResult<RequestBuilder> {
        Ok(self
            .http
            .request(method, self.endpoint(path))
            .headers(self.headers(accept)?))
    }

    pub async fn test_connection(&self) -> AiResult<ConnectionTest> {
        let started = Instant::now();
        let response = self
            .request(reqwest::Method::GET, "models", "application/json")?
            .send()
            .await?;
        let status = response.status();
        if status.is_success() {
            let value = parse_json_response(response).await?;
            return Ok(ConnectionTest {
                provider_id: self.config.id.clone(),
                model: self.config.model.clone(),
                latency_ms: started.elapsed().as_millis(),
                available_models: parse_model_ids(&value),
                used_chat_fallback: false,
            });
        }
        if status.as_u16() != 404 && status.as_u16() != 405 {
            return Err(self.http_status_error(response).await);
        }

        // Some compatible providers implement chat completions but not /models.
        let options = ChatOptions {
            max_tokens: Some(1),
            ..ChatOptions::default()
        };
        let messages = vec![ChatMessage::user("ping")];
        let _ = self.complete_chat(&messages, &options).await?;
        Ok(ConnectionTest {
            provider_id: self.config.id.clone(),
            model: self.config.model.clone(),
            latency_ms: started.elapsed().as_millis(),
            available_models: Vec::new(),
            used_chat_fallback: true,
        })
    }

    pub async fn complete_chat(
        &self,
        messages: &[ChatMessage],
        options: &ChatOptions,
    ) -> AiResult<ChatResponse> {
        options.validate()?;
        let body = self.request_body(messages, options, false)?;
        let response = self
            .request(
                reqwest::Method::POST,
                "chat/completions",
                "application/json",
            )?
            .header(CONTENT_TYPE, "application/json")
            .json(&body)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(self.http_status_error(response).await);
        }
        let value = parse_json_response(response).await?;
        parse_chat_response(&value, self.config.api_key())
    }

    /// Starts an SSE request and returns a bounded event channel. Dropping the
    /// receiver or cancelling `cancel` stops the background HTTP read.
    pub async fn stream_chat(
        &self,
        messages: &[ChatMessage],
        options: &ChatOptions,
        cancel: CancellationToken,
    ) -> AiResult<mpsc::Receiver<AiResult<StreamEvent>>> {
        options.validate()?;
        let body = self.request_body(messages, options, true)?;
        let request = self
            .request(
                reqwest::Method::POST,
                "chat/completions",
                "text/event-stream",
            )?
            .header(CONTENT_TYPE, "application/json")
            .json(&body)
            .send();
        let response = tokio::select! {
            () = cancel.cancelled() => return Err(AiError::Cancelled),
            response = request => response?,
        };
        if !response.status().is_success() {
            return Err(self.http_status_error(response).await);
        }

        let (sender, receiver) = mpsc::channel(64);
        tokio::spawn(async move {
            let mut response = response;
            let mut decoder = SseDecoder::new();
            let result = read_stream(&mut response, &mut decoder, &sender, &cancel).await;
            if let Err(error) = result {
                let _ = sender.send(Err(error)).await;
            }
        });
        Ok(receiver)
    }

    fn request_body(
        &self,
        messages: &[ChatMessage],
        options: &ChatOptions,
        stream: bool,
    ) -> AiResult<Value> {
        let messages = self
            .fit_messages(messages)
            .messages
            .iter()
            .map(ChatMessage::to_openai_value)
            .collect::<AiResult<Vec<_>>>()?;
        let mut body = json!({
            "model": self.config.model,
            "messages": messages,
            "stream": stream,
        });
        let object = body
            .as_object_mut()
            .ok_or_else(|| AiError::InvalidResponse("request body is not an object".to_owned()))?;
        if let Some(temperature) = options.temperature {
            object.insert("temperature".to_owned(), json!(temperature));
        }
        if let Some(max_tokens) = options.max_tokens {
            object.insert("max_tokens".to_owned(), json!(max_tokens));
        }
        if !options.tools.is_empty() {
            object.insert("tools".to_owned(), json!(options.tools));
            if let Some(choice) = &options.tool_choice {
                object.insert("tool_choice".to_owned(), json!(choice));
            }
        }
        Ok(body)
    }

    async fn http_status_error(&self, response: Response) -> AiError {
        let status = response.status().as_u16();
        let body = read_error_body(response).await;
        let message = redact_secret(&body, self.config.api_key());
        AiError::HttpStatus { status, message }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatOptions {
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
    pub tools: Vec<ToolDefinition>,
    pub tool_choice: Option<String>,
}

impl ChatOptions {
    pub fn validate(&self) -> AiResult<()> {
        if let Some(temperature) = self.temperature
            && (!temperature.is_finite() || !(0.0..=2.0).contains(&temperature))
        {
            return Err(AiError::InvalidConfig(
                "temperature must be between 0 and 2".to_owned(),
            ));
        }
        if self.max_tokens == Some(0) {
            return Err(AiError::InvalidConfig(
                "max_tokens must be greater than zero".to_owned(),
            ));
        }
        if self.tools.iter().any(|tool| tool.name.trim().is_empty())
            || self
                .tool_choice
                .as_ref()
                .is_some_and(|choice| choice.trim().is_empty())
        {
            return Err(AiError::InvalidConfig(
                "tool names and tool_choice must not be empty".to_owned(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatResponse {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: Option<String>,
    pub usage: TokenUsage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionTest {
    pub provider_id: String,
    pub model: String,
    pub latency_ms: u128,
    pub available_models: Vec<String>,
    pub used_chat_fallback: bool,
}

async fn read_stream(
    response: &mut Response,
    decoder: &mut SseDecoder,
    sender: &mpsc::Sender<AiResult<StreamEvent>>,
    cancel: &CancellationToken,
) -> AiResult<()> {
    loop {
        let chunk = tokio::select! {
            () = cancel.cancelled() => return Err(AiError::Cancelled),
            () = sender.closed() => return Ok(()),
            chunk = response.chunk() => chunk?,
        };
        let Some(chunk) = chunk else {
            break;
        };
        for frame in decoder.push(&chunk)? {
            for event in parse_stream_events(&frame)? {
                let done = matches!(event, StreamEvent::Done);
                if sender.send(Ok(event)).await.is_err() {
                    return Ok(());
                }
                if done {
                    return Ok(());
                }
            }
        }
    }
    for frame in decoder.finish()? {
        for event in parse_stream_events(&frame)? {
            if sender.send(Ok(event)).await.is_err() {
                return Ok(());
            }
        }
    }
    Ok(())
}

async fn parse_json_response(response: Response) -> AiResult<Value> {
    let bytes = response.bytes().await?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(AiError::InvalidResponse(
            "response body exceeds the 16 MiB limit".to_owned(),
        ));
    }
    serde_json::from_slice(&bytes)
        .map_err(|error| AiError::InvalidResponse(format!("invalid JSON response: {error}")))
}

fn parse_chat_response(value: &Value, api_key: Option<&str>) -> AiResult<ChatResponse> {
    let choice = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .ok_or_else(|| AiError::InvalidResponse("missing choices[0]".to_owned()))?;
    let message = choice
        .get("message")
        .ok_or_else(|| AiError::InvalidResponse("missing choices[0].message".to_owned()))?;
    if let Some(error) = value.get("error") {
        return Err(AiError::InvalidResponse(redact_secret(
            &error.to_string(),
            api_key,
        )));
    }
    let content = match message.get("content") {
        Some(Value::String(content)) => content.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| {
                part.as_str()
                    .or_else(|| part.get("text").and_then(Value::as_str))
            })
            .collect::<Vec<_>>()
            .join(""),
        Some(Value::Null) | None => String::new(),
        Some(_) => {
            return Err(AiError::InvalidResponse(
                "message.content must be a string or content array".to_owned(),
            ));
        }
    };
    let tool_calls = message
        .get("tool_calls")
        .and_then(Value::as_array)
        .map(|calls| {
            calls
                .iter()
                .map(parse_tool_call)
                .collect::<AiResult<Vec<_>>>()
        })
        .transpose()?
        .unwrap_or_default();
    let finish_reason = choice
        .get("finish_reason")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let usage = value.get("usage").map(parse_usage).unwrap_or_default();
    Ok(ChatResponse {
        content,
        tool_calls,
        finish_reason,
        usage,
    })
}

fn parse_tool_call(value: &Value) -> AiResult<ToolCall> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| AiError::InvalidResponse("tool call is missing id".to_owned()))?;
    let function = value
        .get("function")
        .ok_or_else(|| AiError::InvalidResponse("tool call is missing function".to_owned()))?;
    let name = function
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| AiError::InvalidResponse("tool call is missing name".to_owned()))?;
    let arguments = match function.get("arguments") {
        Some(Value::String(arguments)) => serde_json::from_str(arguments).map_err(|error| {
            AiError::InvalidResponse(format!("tool arguments are not valid JSON: {error}"))
        })?,
        Some(arguments) => arguments.clone(),
        None => json!({}),
    };
    let call = ToolCall::new(id, name, arguments)?;
    Ok(call)
}

fn parse_usage(value: &Value) -> TokenUsage {
    TokenUsage {
        prompt_tokens: value.get("prompt_tokens").and_then(Value::as_u64),
        completion_tokens: value.get("completion_tokens").and_then(Value::as_u64),
        total_tokens: value.get("total_tokens").and_then(Value::as_u64),
    }
}

fn parse_model_ids(value: &Value) -> Vec<String> {
    let items = value
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| value.get("models").and_then(Value::as_array))
        .or_else(|| value.as_array());
    items
        .into_iter()
        .flatten()
        .filter_map(|item| {
            item.get("id")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .or_else(|| item.as_str())
                .map(ToOwned::to_owned)
        })
        .take(MAX_MODELS)
        .collect()
}

async fn read_error_body(mut response: Response) -> String {
    let mut bytes = Vec::new();
    while bytes.len() < MAX_ERROR_BODY_BYTES {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let remaining = MAX_ERROR_BODY_BYTES - bytes.len();
                bytes.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
            }
            Ok(None) | Err(_) => break,
        }
    }
    String::from_utf8_lossy(&bytes).trim().to_owned()
}

fn redact_secret(message: &str, secret: Option<&str>) -> String {
    let Some(secret) = secret.filter(|secret| !secret.is_empty()) else {
        return message.to_owned();
    };
    message.replace(secret, "[REDACTED]")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn serve_once(
        status: &'static str,
        content_type: &'static str,
        body: Vec<u8>,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
        let address = listener.local_addr().expect("address");
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut request = vec![0_u8; 64 * 1024];
            let size = socket.read(&mut request).await.expect("read request");
            let request = String::from_utf8_lossy(&request[..size]).into_owned();
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("headers");
            socket.write_all(&body).await.expect("body");
            request
        });
        (format!("http://{address}/v1"), task)
    }

    fn config(base: String) -> AiProviderConfig {
        AiProviderConfig::new("local", "Local test", base, "test-model").with_api_key("do-not-log")
    }

    #[tokio::test]
    async fn connection_test_uses_models_and_redacts_key_in_debug() {
        let (base, request) = serve_once(
            "200 OK",
            "application/json",
            br#"{"data":[{"id":"model-a"},{"id":"model-b"}]}"#.to_vec(),
        )
        .await;
        let client = AiClient::new(config(base)).expect("client");
        let result = client.test_connection().await.expect("connection");
        let request = request.await.expect("server");
        assert_eq!(result.available_models, ["model-a", "model-b"]);
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer")
        );
        assert!(format!("{:?}", client).contains("[REDACTED]"));
        assert!(!format!("{:?}", client).contains("do-not-log"));
    }

    #[tokio::test]
    async fn connection_test_falls_back_to_chat_when_models_is_missing() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");
        let task = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut socket, _) = listener.accept().await.expect("accept");
                let mut request = vec![0_u8; 64 * 1024];
                let size = socket.read(&mut request).await.expect("read");
                let _request = String::from_utf8_lossy(&request[..size]).into_owned();
                let (status, body) = if attempt == 0 {
                    ("404 Not Found", "{}".to_owned())
                } else {
                    (
                        "200 OK",
                        r#"{"choices":[{"message":{"content":"pong"},"finish_reason":"stop"}]}"#
                            .to_owned(),
                    )
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.expect("write");
            }
        });
        let client = AiClient::new(config(format!("http://{address}/v1"))).expect("client");
        let result = client.test_connection().await.expect("fallback");
        task.await.expect("server");
        assert!(result.used_chat_fallback);
    }

    #[tokio::test]
    async fn streaming_collects_deltas_usage_and_done() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"hello \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"world\"}}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"total_tokens\":7}}\n\n",
            "data: [DONE]\n\n"
        )
        .as_bytes()
        .to_vec();
        let (base, request) = serve_once("200 OK", "text/event-stream", body).await;
        let client = AiClient::new(config(base)).expect("client");
        let mut receiver = client
            .stream_chat(
                &[ChatMessage::user("hello")],
                &ChatOptions::default(),
                CancellationToken::new(),
            )
            .await
            .expect("stream");
        let mut content = String::new();
        let mut usage = None;
        while let Some(event) = receiver.recv().await {
            match event.expect("event") {
                StreamEvent::Delta { content: delta } => content.push_str(&delta),
                StreamEvent::Usage(value) => usage = Some(value),
                StreamEvent::Done => break,
                _ => {}
            }
        }
        request.await.expect("server");
        assert_eq!(content, "hello world");
        assert_eq!(usage.and_then(|value| value.total_tokens), Some(7));
    }

    #[tokio::test]
    async fn streaming_cancellation_stops_the_request() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut request = [0_u8; 4096];
            let _ = socket.read(&mut request).await;
            let response = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
            socket
                .write_all(response.as_bytes())
                .await
                .expect("headers");
            tokio::time::sleep(Duration::from_secs(2)).await;
        });
        let client = AiClient::new(config(format!("http://{address}/v1"))).expect("client");
        let cancel = CancellationToken::new();
        let mut receiver = client
            .stream_chat(
                &[ChatMessage::user("hello")],
                &ChatOptions::default(),
                cancel.clone(),
            )
            .await
            .expect("stream");
        cancel.cancel();
        let event = tokio::time::timeout(Duration::from_secs(1), receiver.recv())
            .await
            .expect("timeout")
            .expect("event");
        assert!(matches!(event, Err(AiError::Cancelled)));
        task.abort();
    }

    #[tokio::test]
    async fn non_streaming_response_parses_tool_calls_and_usage() {
        let body = br#"{
            "choices": [{
                "message": {
                    "content": "",
                    "tool_calls": [{
                        "id": "call-1",
                        "type": "function",
                        "function": {"name": "read_file", "arguments": "{\"path\":\"/etc/hosts\"}"}
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": {"prompt_tokens": 4, "completion_tokens": 2, "total_tokens": 6}
        }"#
        .to_vec();
        let (base, request) = serve_once("200 OK", "application/json", body).await;
        let client = AiClient::new(config(base)).expect("client");
        let response = client
            .complete_chat(&[ChatMessage::user("inspect")], &ChatOptions::default())
            .await
            .expect("response");
        request.await.expect("server");
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].name, "read_file");
        assert_eq!(response.usage.total_tokens, Some(6));
        assert_eq!(response.finish_reason.as_deref(), Some("tool_calls"));
    }

    #[tokio::test]
    async fn provider_error_body_never_exposes_the_api_key() {
        let (base, request) = serve_once(
            "401 Unauthorized",
            "text/plain",
            b"bad key do-not-log".to_vec(),
        )
        .await;
        let client = AiClient::new(config(base)).expect("client");
        let error = client
            .complete_chat(&[ChatMessage::user("hello")], &ChatOptions::default())
            .await
            .expect_err("error status");
        request.await.expect("server");
        assert!(matches!(error, AiError::HttpStatus { status: 401, .. }));
        assert!(!error.to_string().contains("do-not-log"));
        assert!(error.to_string().contains("[REDACTED]"));
    }
}

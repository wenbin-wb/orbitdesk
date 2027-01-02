use std::collections::HashMap;
use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::protocol::{McpDispatch, McpProcessor, McpTransportError};

const MAX_HEADER_BYTES: usize = 16 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct McpHttpConfig {
    pub enabled: bool,
    pub bind_addr: SocketAddr,
    pub bearer_token: String,
    pub max_header_bytes: usize,
    pub io_timeout: Duration,
}

impl Default for McpHttpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            bearer_token: String::new(),
            max_header_bytes: MAX_HEADER_BYTES,
            io_timeout: IO_TIMEOUT,
        }
    }
}

impl fmt::Debug for McpHttpConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("McpHttpConfig")
            .field("enabled", &self.enabled)
            .field("bind_addr", &self.bind_addr)
            .field(
                "bearer_token",
                &(!self.bearer_token.is_empty()).then_some("[REDACTED]"),
            )
            .field("max_header_bytes", &self.max_header_bytes)
            .field("io_timeout", &self.io_timeout)
            .finish()
    }
}

impl McpHttpConfig {
    fn validate(&self) -> io::Result<()> {
        if !self.enabled {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "MCP HTTP service is disabled",
            ));
        }
        if self.bind_addr.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "MCP HTTP service may only bind to 127.0.0.1",
            ));
        }
        if self.bearer_token.is_empty()
            || self
                .bearer_token
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "MCP HTTP bearer token must be non-empty and contain no whitespace",
            ));
        }
        if self.max_header_bytes < 1024 || self.io_timeout.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "MCP HTTP header limit and timeout must be valid",
            ));
        }
        Ok(())
    }
}

pub struct McpHttpServer {
    listener: TcpListener,
    processor: Arc<McpProcessor>,
    config: McpHttpConfig,
}

impl McpHttpServer {
    pub async fn bind(processor: Arc<McpProcessor>, config: McpHttpConfig) -> io::Result<Self> {
        config.validate()?;
        let listener = TcpListener::bind(config.bind_addr).await?;
        Ok(Self {
            listener,
            processor,
            config,
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub async fn serve(self, cancel: CancellationToken) -> io::Result<()> {
        let mut tasks = JoinSet::new();
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                accepted = self.listener.accept() => {
                    let (stream, _) = accepted?;
                    let processor = Arc::clone(&self.processor);
                    let config = self.config.clone();
                    tasks.spawn(async move {
                        let _ = handle_connection(stream, processor, config).await;
                    });
                }
                Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            }
        }
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
        self.processor.shutdown().await;
        Ok(())
    }
}

struct HttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, Vec<String>>,
    body: Vec<u8>,
}

struct HttpResponse {
    status: u16,
    reason: &'static str,
    content_type: Option<&'static str>,
    extra_headers: Vec<(&'static str, &'static str)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn json(status: u16, reason: &'static str, body: &[u8]) -> Self {
        Self {
            status,
            reason,
            content_type: Some("application/json; charset=utf-8"),
            extra_headers: Vec::new(),
            body: body.to_vec(),
        }
    }

    fn empty(status: u16, reason: &'static str) -> Self {
        Self {
            status,
            reason,
            content_type: None,
            extra_headers: Vec::new(),
            body: Vec::new(),
        }
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    processor: Arc<McpProcessor>,
    config: McpHttpConfig,
) -> io::Result<()> {
    let max_request_bytes = processor.config().max_request_bytes;
    let request = match tokio::time::timeout(
        config.io_timeout,
        read_request(&mut stream, &config, max_request_bytes),
    )
    .await
    {
        Ok(Ok(request)) => request,
        Ok(Err(response)) => {
            write_response(&mut stream, response).await?;
            return Ok(());
        }
        Err(_) => {
            write_response(&mut stream, simple_error(408, "Request Timeout")).await?;
            return Ok(());
        }
    };
    let response = route_request(&processor, &config, request).await;
    write_response(&mut stream, response).await
}

async fn route_request(
    processor: &Arc<McpProcessor>,
    config: &McpHttpConfig,
    request: HttpRequest,
) -> HttpResponse {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/health") => {
            let body = br#"{"status":"ok","service":"orbitdesk-mcp"}"#;
            HttpResponse::json(200, "OK", body)
        }
        ("POST", "/mcp") => {
            if !authorized(&request.headers, &config.bearer_token) {
                let mut response =
                    HttpResponse::json(401, "Unauthorized", br#"{"error":"unauthorized"}"#);
                response
                    .extra_headers
                    .push(("WWW-Authenticate", "Bearer realm=\"orbitdesk-mcp\""));
                return response;
            }
            if !is_json_content_type(&request.headers) {
                return simple_error(415, "Unsupported Media Type");
            }
            let dispatch = processor.dispatch_bytes(&request.body).await;
            dispatch_response(dispatch)
        }
        (_, "/health") | (_, "/mcp") => simple_error(405, "Method Not Allowed"),
        _ => simple_error(404, "Not Found"),
    }
}

fn dispatch_response(dispatch: McpDispatch) -> HttpResponse {
    let body = dispatch
        .response
        .as_ref()
        .and_then(|response| serde_json::to_vec(response).ok())
        .unwrap_or_default();
    match dispatch.transport_error {
        Some(McpTransportError::TooLarge) => HttpResponse::json(413, "Payload Too Large", &body),
        Some(McpTransportError::Parse) => HttpResponse::json(400, "Bad Request", &body),
        None if dispatch.response.is_some() => HttpResponse::json(200, "OK", &body),
        None => HttpResponse::empty(202, "Accepted"),
    }
}

async fn read_request(
    stream: &mut TcpStream,
    config: &McpHttpConfig,
    max_request_bytes: usize,
) -> Result<HttpRequest, HttpResponse> {
    let mut header_bytes = Vec::new();
    let mut buffer = [0_u8; 4096];
    let header_end = loop {
        let read = stream
            .read(&mut buffer)
            .await
            .map_err(|_| simple_error(400, "Bad Request"))?;
        if read == 0 {
            return Err(simple_error(400, "Bad Request"));
        }
        header_bytes.extend_from_slice(&buffer[..read]);
        if header_bytes.len() > config.max_header_bytes {
            return Err(simple_error(431, "Request Header Fields Too Large"));
        }
        if let Some(index) = header_bytes
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
        {
            break index + 4;
        }
    };
    let head = std::str::from_utf8(&header_bytes[..header_end])
        .map_err(|_| simple_error(400, "Bad Request"))?;
    let mut lines = head.split("\r\n");
    let request_line = lines
        .next()
        .ok_or_else(|| simple_error(400, "Bad Request"))?;
    let mut request_parts = request_line.split_whitespace();
    let method = request_parts
        .next()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| simple_error(400, "Bad Request"))?
        .to_ascii_uppercase();
    let target = request_parts
        .next()
        .filter(|value| value.starts_with('/'))
        .ok_or_else(|| simple_error(400, "Bad Request"))?;
    let version = request_parts.next().unwrap_or_default();
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") || request_parts.next().is_some() {
        return Err(simple_error(400, "Bad Request"));
    }
    let path = target.split('?').next().unwrap_or("/").to_owned();

    let mut headers: HashMap<String, Vec<String>> = HashMap::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| simple_error(400, "Bad Request"))?;
        let name = name.trim().to_ascii_lowercase();
        if name.is_empty()
            || name
                .chars()
                .any(|character| !character.is_ascii_alphanumeric() && character != '-')
        {
            return Err(simple_error(400, "Bad Request"));
        }
        headers
            .entry(name)
            .or_default()
            .push(value.trim().to_owned());
    }
    if version == "HTTP/1.1" {
        let hosts = headers.get("host").map(Vec::as_slice).unwrap_or_default();
        if hosts.len() != 1 || !loopback_host(&hosts[0]) {
            return Err(simple_error(403, "Forbidden"));
        }
    }

    let mut body = Vec::new();
    if method == "POST" && path == "/mcp" {
        if headers.get("transfer-encoding").is_some_and(|values| {
            values
                .iter()
                .any(|value| !value.eq_ignore_ascii_case("identity"))
        }) {
            return Err(simple_error(400, "Bad Request"));
        }
        let lengths = headers
            .get("content-length")
            .map(Vec::as_slice)
            .unwrap_or_default();
        if lengths.is_empty() {
            return Err(simple_error(411, "Length Required"));
        }
        if lengths.len() != 1 {
            return Err(simple_error(400, "Bad Request"));
        }
        let length = lengths[0]
            .parse::<usize>()
            .map_err(|_| simple_error(400, "Bad Request"))?;
        if length > max_request_bytes {
            return Err(simple_error(413, "Payload Too Large"));
        }
        if headers.get("expect").is_some_and(|values| {
            values
                .iter()
                .any(|value| value.eq_ignore_ascii_case("100-continue"))
        }) {
            stream
                .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                .await
                .map_err(|_| simple_error(400, "Bad Request"))?;
        }
        body.resize(length, 0);
        let prefix = &header_bytes[header_end..];
        let copied = prefix.len().min(length);
        body[..copied].copy_from_slice(&prefix[..copied]);
        if copied < length {
            stream
                .read_exact(&mut body[copied..])
                .await
                .map_err(|_| simple_error(400, "Bad Request"))?;
        }
    }
    Ok(HttpRequest {
        method,
        path,
        headers,
        body,
    })
}

fn authorized(headers: &HashMap<String, Vec<String>>, expected: &str) -> bool {
    let values = headers
        .get("authorization")
        .map(Vec::as_slice)
        .unwrap_or_default();
    if values.len() != 1 {
        return false;
    }
    let Some((scheme, token)) = values[0].split_once(' ') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("bearer") {
        return false;
    }
    let token = token.trim();
    if token.is_empty() {
        return false;
    }
    let expected_hash = Sha256::digest(expected.as_bytes());
    let actual_hash = Sha256::digest(token.as_bytes());
    bool::from(expected_hash.ct_eq(&actual_hash))
}

fn is_json_content_type(headers: &HashMap<String, Vec<String>>) -> bool {
    headers
        .get("content-type")
        .and_then(|values| values.first())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
}

fn loopback_host(host: &str) -> bool {
    let host = host.trim();
    let hostname = if let Some(rest) = host.strip_prefix('[') {
        rest.split_once(']').map(|(name, _)| name).unwrap_or(rest)
    } else {
        host.split_once(':').map(|(name, _)| name).unwrap_or(host)
    };
    matches!(
        hostname.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost"
    )
}

fn simple_error(status: u16, reason: &'static str) -> HttpResponse {
    let body = serde_json::json!({ "error": reason.to_ascii_lowercase() });
    HttpResponse::json(status, reason, body.to_string().as_bytes())
}

async fn write_response(stream: &mut TcpStream, response: HttpResponse) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n",
        response.status,
        response.reason,
        response.body.len()
    );
    if let Some(content_type) = response.content_type {
        head.push_str(&format!("Content-Type: {content_type}\r\n"));
    }
    for (name, value) in response.extra_headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(&response.body).await?;
    stream.flush().await
}

use std::fmt;
use std::process::Stdio;

use base64::Engine as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, copy};
use tokio::net::TcpStream;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::connector::TunnelStream;
use crate::error::TransportError;
use crate::ssh::SecretText;
use crate::target::normalize_host;

const MAX_PROXY_HOST_BYTES: usize = 255;
const MAX_PROXY_USERNAME_BYTES: usize = 255;
const MAX_PROXY_COMMAND_BYTES: usize = 4_096;
const MAX_PROXY_HEADER_BYTES: usize = 16 * 1024;

#[derive(Clone)]
enum OutboundProxyAuth {
    None,
    UserPassword {
        username: String,
        password: SecretText,
    },
}

impl fmt::Debug for OutboundProxyAuth {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => formatter.write_str("None"),
            Self::UserPassword { .. } => formatter.write_str("UserPassword([REDACTED])"),
        }
    }
}

#[derive(Clone)]
pub struct SshOutboundProxy {
    kind: OutboundProxyKind,
}

#[derive(Clone)]
enum OutboundProxyKind {
    Socks5 {
        host: String,
        port: u16,
        auth: OutboundProxyAuth,
    },
    HttpConnect {
        host: String,
        port: u16,
        auth: OutboundProxyAuth,
    },
    Command {
        command: SecretText,
    },
}

impl fmt::Debug for SshOutboundProxy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            OutboundProxyKind::Socks5 { host, port, auth } => formatter
                .debug_struct("Socks5")
                .field("host", host)
                .field("port", port)
                .field("auth", auth)
                .finish(),
            OutboundProxyKind::HttpConnect { host, port, auth } => formatter
                .debug_struct("HttpConnect")
                .field("host", host)
                .field("port", port)
                .field("auth", auth)
                .finish(),
            OutboundProxyKind::Command { .. } => formatter
                .debug_struct("Command")
                .field("command", &"[REDACTED]")
                .finish(),
        }
    }
}

impl SshOutboundProxy {
    pub fn socks5(host: &str, port: u16) -> Result<Self, TransportError> {
        Self::socks5_with_auth(host, port, None, None)
    }

    pub fn socks5_with_auth(
        host: &str,
        port: u16,
        username: Option<&str>,
        password: Option<&str>,
    ) -> Result<Self, TransportError> {
        Ok(Self {
            kind: OutboundProxyKind::Socks5 {
                host: validate_proxy_host(host)?,
                port: validate_proxy_port(port, 1080)?,
                auth: validate_proxy_auth(username, password)?,
            },
        })
    }

    pub fn http_connect(host: &str, port: u16) -> Result<Self, TransportError> {
        Self::http_connect_with_auth(host, port, None, None)
    }

    pub fn http_connect_with_auth(
        host: &str,
        port: u16,
        username: Option<&str>,
        password: Option<&str>,
    ) -> Result<Self, TransportError> {
        Ok(Self {
            kind: OutboundProxyKind::HttpConnect {
                host: validate_proxy_host(host)?,
                port: validate_proxy_port(port, 8080)?,
                auth: validate_proxy_auth(username, password)?,
            },
        })
    }

    pub fn command(command: &str) -> Result<Self, TransportError> {
        let trimmed = command.trim();
        if trimmed.is_empty()
            || trimmed.len() > MAX_PROXY_COMMAND_BYTES
            || trimmed.chars().any(|character| {
                character == '\0' || (character.is_control() && !character.is_whitespace())
            })
        {
            return Err(TransportError::OutboundProxyInvalid(
                "ProxyCommand 为空、过长或包含控制字符".to_owned(),
            ));
        }
        tokenize_proxy_command(trimmed)?;
        Ok(Self {
            kind: OutboundProxyKind::Command {
                command: SecretText::new(trimmed),
            },
        })
    }
}

pub(crate) async fn connect_outbound_proxy(
    proxy: &SshOutboundProxy,
    target_host: &str,
    target_port: u16,
    target_user: &str,
    cancel: &CancellationToken,
) -> Result<Box<dyn TunnelStream>, TransportError> {
    match &proxy.kind {
        OutboundProxyKind::Socks5 { host, port, auth } => {
            let stream = connect_stream(host, *port, cancel).await?;
            Ok(Box::new(
                handshake_socks5(stream, target_host, target_port, auth).await?,
            ))
        }
        OutboundProxyKind::HttpConnect { host, port, auth } => {
            let stream = connect_stream(host, *port, cancel).await?;
            Ok(Box::new(
                handshake_http_connect(stream, target_host, target_port, auth).await?,
            ))
        }
        OutboundProxyKind::Command { command } => {
            spawn_proxy_command(
                command.expose(),
                target_host,
                target_port,
                target_user,
                cancel,
            )
            .await
        }
    }
}

async fn connect_stream(
    host: &str,
    port: u16,
    cancel: &CancellationToken,
) -> Result<TcpStream, TransportError> {
    let stream = tokio::select! {
        _ = cancel.cancelled() => return Err(TransportError::Cancelled),
        result = TcpStream::connect((host, port)) => result.map_err(|error| {
            TransportError::OutboundProxyConnect(format!(
                "连接出站代理 {host}:{port} 失败: {error}"
            ))
        })?,
    };
    stream.set_nodelay(true)?;
    Ok(stream)
}

async fn handshake_socks5(
    mut stream: TcpStream,
    target_host: &str,
    target_port: u16,
    auth: &OutboundProxyAuth,
) -> Result<TcpStream, TransportError> {
    let method = if matches!(auth, OutboundProxyAuth::UserPassword { .. }) {
        0x02
    } else {
        0x00
    };
    stream
        .write_all(&[0x05, 0x01, method])
        .await
        .map_err(proxy_io)?;
    let mut response = [0_u8; 2];
    stream.read_exact(&mut response).await.map_err(proxy_io)?;
    if response[0] != 0x05 {
        return Err(TransportError::OutboundProxyProtocol(
            "SOCKS5 代理版本无效".to_owned(),
        ));
    }
    match (response[1], auth) {
        (0x00, OutboundProxyAuth::None) => {}
        (0x02, OutboundProxyAuth::UserPassword { username, password }) => {
            if username.len() > MAX_PROXY_USERNAME_BYTES
                || password.expose().len() > MAX_PROXY_USERNAME_BYTES
            {
                return Err(TransportError::OutboundProxyInvalid(
                    "SOCKS5 用户名或密码过长".to_owned(),
                ));
            }
            let mut request = Vec::with_capacity(3 + username.len() + password.expose().len());
            request.push(0x01);
            request.push(username.len() as u8);
            request.extend_from_slice(username.as_bytes());
            request.push(password.expose().len() as u8);
            request.extend_from_slice(password.expose().as_bytes());
            stream.write_all(&request).await.map_err(proxy_io)?;
            stream.read_exact(&mut response).await.map_err(proxy_io)?;
            if response != [0x01, 0x00] {
                return Err(TransportError::OutboundProxyProtocol(
                    "SOCKS5 用户名密码认证被拒绝".to_owned(),
                ));
            }
        }
        _ => {
            return Err(TransportError::OutboundProxyProtocol(
                "SOCKS5 代理未接受配置的认证方式".to_owned(),
            ));
        }
    }

    let mut request = vec![0x05, 0x01, 0x00];
    if let Ok(address) = target_host.parse::<std::net::IpAddr>() {
        match address {
            std::net::IpAddr::V4(address) => {
                request.push(0x01);
                request.extend_from_slice(&address.octets());
            }
            std::net::IpAddr::V6(address) => {
                request.push(0x04);
                request.extend_from_slice(&address.octets());
            }
        }
    } else {
        if target_host.is_empty() || target_host.len() > MAX_PROXY_HOST_BYTES {
            return Err(TransportError::InvalidTarget);
        }
        request.push(0x03);
        request.push(target_host.len() as u8);
        request.extend_from_slice(target_host.as_bytes());
    }
    request.extend_from_slice(&target_port.to_be_bytes());
    stream.write_all(&request).await.map_err(proxy_io)?;

    let mut header = [0_u8; 4];
    stream.read_exact(&mut header).await.map_err(proxy_io)?;
    if header[0] != 0x05 || header[2] != 0x00 {
        return Err(TransportError::OutboundProxyProtocol(
            "SOCKS5 响应头无效".to_owned(),
        ));
    }
    if header[1] != 0x00 {
        return Err(TransportError::OutboundProxyProtocol(format!(
            "SOCKS5 代理拒绝连接（响应码 {}）",
            header[1]
        )));
    }
    let address_length = match header[3] {
        0x01 => 4,
        0x04 => 16,
        0x03 => {
            let mut length = [0_u8; 1];
            stream.read_exact(&mut length).await.map_err(proxy_io)?;
            usize::from(length[0])
        }
        _ => {
            return Err(TransportError::OutboundProxyProtocol(
                "SOCKS5 响应地址类型无效".to_owned(),
            ));
        }
    };
    let mut remaining = vec![0_u8; address_length + 2];
    stream.read_exact(&mut remaining).await.map_err(proxy_io)?;
    Ok(stream)
}

async fn handshake_http_connect(
    mut stream: TcpStream,
    target_host: &str,
    target_port: u16,
    auth: &OutboundProxyAuth,
) -> Result<TcpStream, TransportError> {
    let authority = if target_host.contains(':') && !target_host.starts_with('[') {
        format!("[{target_host}]:{target_port}")
    } else {
        format!("{target_host}:{target_port}")
    };
    let mut request = format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Connection: keep-alive\r\n"
    );
    if let OutboundProxyAuth::UserPassword { username, password } = auth {
        let credentials = base64::engine::general_purpose::STANDARD
            .encode(format!("{username}:{}", password.expose()));
        request.push_str(&format!("Proxy-Authorization: Basic {credentials}\r\n"));
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(proxy_io)?;
    let mut response = Vec::new();
    let mut byte = [0_u8; 1];
    while response.len() < MAX_PROXY_HEADER_BYTES {
        stream.read_exact(&mut byte).await.map_err(proxy_io)?;
        response.push(byte[0]);
        if response.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    if !response.ends_with(b"\r\n\r\n") {
        return Err(TransportError::OutboundProxyProtocol(
            "HTTP CONNECT 响应头超过大小上限".to_owned(),
        ));
    }
    let first_line = response
        .split(|byte| *byte == b'\n')
        .next()
        .and_then(|line| std::str::from_utf8(line).ok())
        .unwrap_or_default()
        .trim();
    let status = first_line
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse::<u16>().ok());
    if !matches!(status, Some(200..=299)) {
        return Err(TransportError::OutboundProxyProtocol(format!(
            "HTTP CONNECT 被代理拒绝: {first_line}"
        )));
    }
    Ok(stream)
}

async fn spawn_proxy_command(
    template: &str,
    target_host: &str,
    target_port: u16,
    target_user: &str,
    cancel: &CancellationToken,
) -> Result<Box<dyn TunnelStream>, TransportError> {
    let tokens = tokenize_proxy_command(template)?;
    let mut expanded = tokens
        .into_iter()
        .map(|token| expand_proxy_token(&token, target_host, target_port, target_user))
        .collect::<Vec<_>>();
    if expanded.is_empty() {
        return Err(TransportError::OutboundProxyInvalid(
            "ProxyCommand 为空".to_owned(),
        ));
    }
    let program = expanded.remove(0);
    let mut command = Command::new(&program);
    command
        .args(expanded)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if cancel.is_cancelled() {
        return Err(TransportError::Cancelled);
    }
    let mut child = command.spawn().map_err(|error| {
        TransportError::OutboundProxyConnect(format!("无法启动 ProxyCommand {program}: {error}"))
    })?;
    let mut child_stdin = child.stdin.take().ok_or_else(|| {
        TransportError::OutboundProxyConnect("ProxyCommand 未提供 stdin".to_owned())
    })?;
    let mut child_stdout = child.stdout.take().ok_or_else(|| {
        TransportError::OutboundProxyConnect("ProxyCommand 未提供 stdout".to_owned())
    })?;
    let (client, server) = tokio::io::duplex(64 * 1024);
    let child_cancel = cancel.child_token();
    tokio::spawn(async move {
        let (mut server_read, mut server_write) = tokio::io::split(server);
        tokio::select! {
            _ = child_cancel.cancelled() => {}
            _ = copy(&mut server_read, &mut child_stdin) => {}
            _ = copy(&mut child_stdout, &mut server_write) => {}
        }
        let _ = child.start_kill();
        let _ = child.wait().await;
    });
    Ok(Box::new(client))
}

fn tokenize_proxy_command(input: &str) -> Result<Vec<String>, TransportError> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut token_started = false;
    for character in input.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            token_started = true;
            continue;
        }
        if character == '\\' && quote != Some('\'') {
            escaped = true;
            token_started = true;
            continue;
        }
        if let Some(active) = quote {
            if character == active {
                quote = None;
            } else {
                current.push(character);
            }
            token_started = true;
            continue;
        }
        match character {
            '\'' | '"' => {
                quote = Some(character);
                token_started = true;
            }
            character if character.is_whitespace() => {
                if token_started {
                    tokens.push(std::mem::take(&mut current));
                    token_started = false;
                }
            }
            _ => {
                current.push(character);
                token_started = true;
            }
        }
    }
    if escaped || quote.is_some() {
        return Err(TransportError::OutboundProxyInvalid(
            "ProxyCommand 引号或转义不完整".to_owned(),
        ));
    }
    if token_started {
        tokens.push(current);
    }
    if tokens
        .first()
        .is_none_or(|program| program.trim().is_empty())
    {
        return Err(TransportError::OutboundProxyInvalid(
            "ProxyCommand 缺少可执行程序".to_owned(),
        ));
    }
    Ok(tokens)
}

fn expand_proxy_token(token: &str, host: &str, port: u16, user: &str) -> String {
    let mut output = String::with_capacity(token.len());
    let mut characters = token.chars();
    while let Some(character) = characters.next() {
        if character != '%' {
            output.push(character);
            continue;
        }
        match characters.next() {
            Some('%') => output.push('%'),
            Some('h') => output.push_str(host),
            Some('p') => output.push_str(&port.to_string()),
            Some('r') => output.push_str(user),
            Some('n') => output.push_str(host),
            Some(other) => {
                output.push('%');
                output.push(other);
            }
            None => output.push('%'),
        }
    }
    output
}

fn validate_proxy_host(host: &str) -> Result<String, TransportError> {
    let host = normalize_host(host)
        .map_err(|_| TransportError::OutboundProxyInvalid("代理主机无效".to_owned()))?;
    if host.len() > MAX_PROXY_HOST_BYTES {
        return Err(TransportError::OutboundProxyInvalid(
            "代理主机过长".to_owned(),
        ));
    }
    Ok(host)
}

fn validate_proxy_port(port: u16, default: u16) -> Result<u16, TransportError> {
    let port = if port == 0 { default } else { port };
    if port == 0 {
        return Err(TransportError::OutboundProxyInvalid(
            "代理端口无效".to_owned(),
        ));
    }
    Ok(port)
}

fn validate_proxy_auth(
    username: Option<&str>,
    password: Option<&str>,
) -> Result<OutboundProxyAuth, TransportError> {
    let username = username.map(str::trim).filter(|value| !value.is_empty());
    let password = password.filter(|value| !value.is_empty());
    match (username, password) {
        (None, None) => Ok(OutboundProxyAuth::None),
        (Some(username), Some(password))
            if username.len() <= MAX_PROXY_USERNAME_BYTES
                && password.len() <= MAX_PROXY_USERNAME_BYTES
                && !username.chars().any(char::is_control)
                && !password.chars().any(char::is_control) =>
        {
            Ok(OutboundProxyAuth::UserPassword {
                username: username.to_owned(),
                password: SecretText::new(password),
            })
        }
        (Some(_), None) => Err(TransportError::OutboundProxyInvalid(
            "代理用户名和密码必须同时配置".to_owned(),
        )),
        (None, Some(_)) => Err(TransportError::OutboundProxyInvalid(
            "配置代理密码时必须同时配置用户名".to_owned(),
        )),
        _ => Err(TransportError::OutboundProxyInvalid(
            "代理用户名或密码无效".to_owned(),
        )),
    }
}

fn proxy_io(error: std::io::Error) -> TransportError {
    TransportError::OutboundProxyConnect(format!("代理握手失败: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_command_tokenization_quotes_and_placeholders() {
        assert_eq!(
            tokenize_proxy_command(r#""/usr/bin/env" 'ssh' bazooka -host %h -port %p"#)
                .expect("tokens"),
            vec![
                "/usr/bin/env".to_owned(),
                "ssh".to_owned(),
                "bazooka".to_owned(),
                "-host".to_owned(),
                "%h".to_owned(),
                "-port".to_owned(),
                "%p".to_owned(),
            ]
        );
        assert_eq!(
            expand_proxy_token("ssh-%r@%h:%p-%%", "edge.example", 2222, "ops"),
            "ssh-ops@edge.example:2222-%"
        );
        assert!(tokenize_proxy_command("'unterminated").is_err());
        assert!(
            SshOutboundProxy::http_connect_with_auth("127.0.0.1", 8080, Some("u"), None).is_err()
        );
    }
}

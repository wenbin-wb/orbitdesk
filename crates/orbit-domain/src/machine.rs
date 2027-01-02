use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::OrbitError;
use crate::network::{ProxyJump, normalize_host, normalize_port, normalize_user};
use crate::secret::SecretString;

const MAX_MACHINE_ID_CHARS: usize = 128;
const MAX_PASSWORD_CHARS: usize = 4096;
const MAX_STATUS_ERROR_CHARS: usize = 300;
const MAX_TAGS: usize = 20;
const MAX_TAG_CHARS: usize = 32;
const MAX_SERVER_ALIVE_INTERVAL_SECONDS: u32 = 86_400;
const MAX_SERVER_ALIVE_COUNT_MAX: u32 = 100;
const MAX_PROXY_HOST_CHARS: usize = 255;
const MAX_PROXY_USERNAME_CHARS: usize = 255;
const MAX_PROXY_COMMAND_CHARS: usize = 4_096;
const MAX_IDENTITY_AGENT_CHARS: usize = 4_096;
const MAX_TOTP_SECRET_CHARS: usize = 128;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineProtocol {
    #[default]
    #[serde(alias = "sftp")]
    Ssh,
    Ftp,
    Ftps,
    Telnet,
}

impl MachineProtocol {
    pub fn parse(value: Option<&str>) -> Result<Self, OrbitError> {
        let raw = value.unwrap_or("ssh");
        if raw.chars().any(char::is_control) {
            return Err(OrbitError::invalid_argument("主机协议包含非法控制字符"));
        }
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "ssh" | "sftp" => Ok(Self::Ssh),
            "ftp" => Ok(Self::Ftp),
            "ftps" => Ok(Self::Ftps),
            "telnet" => Ok(Self::Telnet),
            _ => Err(OrbitError::invalid_argument("不支持的主机协议")),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::Ftp => "ftp",
            Self::Ftps => "ftps",
            Self::Telnet => "telnet",
        }
    }

    pub const fn default_port(self) -> u16 {
        match self {
            Self::Ssh => 22,
            Self::Ftp => 21,
            Self::Ftps => 21,
            Self::Telnet => 23,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Ssh => "SSH",
            Self::Ftp => "FTP",
            Self::Ftps => "FTPS",
            Self::Telnet => "Telnet",
        }
    }

    pub const fn supports_terminal(self) -> bool {
        matches!(self, Self::Ssh | Self::Telnet)
    }

    pub const fn supports_files(self) -> bool {
        matches!(self, Self::Ssh | Self::Ftp | Self::Ftps)
    }
}

impl fmt::Display for MachineProtocol {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for MachineProtocol {
    type Err = OrbitError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(Some(value))
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MachineId(String);

impl MachineId {
    pub fn parse(value: impl Into<String>) -> Result<Self, OrbitError> {
        let value = value.into();
        let trimmed = value.trim();
        let valid = !trimmed.is_empty()
            && trimmed.chars().count() <= MAX_MACHINE_ID_CHARS
            && !trimmed
                .chars()
                .any(|character| character.is_control() || character.is_whitespace());
        if !valid {
            return Err(OrbitError::invalid_argument("节点标识格式无效"));
        }
        Ok(Self(trimmed.to_owned()))
    }

    pub fn generate() -> Self {
        Self(format!("machine_{}", Uuid::new_v4()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for MachineId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("MachineId").field(&self.0).finish()
    }
}

impl fmt::Display for MachineId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl FromStr for MachineId {
    type Err = OrbitError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    #[default]
    Password,
    Key,
    #[serde(
        alias = "publickey_agent",
        alias = "public_key_agent",
        alias = "publickey-agent",
        alias = "public-key-agent",
        alias = "ssh_agent",
        alias = "ssh-agent"
    )]
    Agent,
    #[serde(
        alias = "interactive",
        alias = "keyboard-interactive",
        alias = "keyboardinteractive",
        alias = "kbd_interactive",
        alias = "kbd-interactive",
        alias = "mfa"
    )]
    KeyboardInteractive,
}

impl AuthMethod {
    pub fn parse(value: Option<&str>) -> Result<Self, OrbitError> {
        let normalized = value.unwrap_or("password").trim().to_ascii_lowercase();
        let canonical = normalized.replace(['-', ' '], "_");
        match canonical.as_str() {
            "" | "password" | "pass" => Ok(Self::Password),
            "key" | "publickey" | "public_key" | "private_key" => Ok(Self::Key),
            "agent" | "publickey_agent" | "public_key_agent" | "ssh_agent" | "sshagent" => {
                Ok(Self::Agent)
            }
            "keyboard_interactive"
            | "keyboardinteractive"
            | "interactive"
            | "kbd_interactive"
            | "kbdinteractive"
            | "mfa" => Ok(Self::KeyboardInteractive),
            _ => Err(OrbitError::invalid_argument("不支持的验证方式")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Key => "key",
            Self::Agent => "agent",
            Self::KeyboardInteractive => "keyboard_interactive",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SshOutboundProxyMode {
    #[default]
    Direct,
    Socks5,
    HttpConnect,
    Command,
}

impl SshOutboundProxyMode {
    pub fn parse(value: Option<&str>) -> Result<Self, OrbitError> {
        let raw = value.unwrap_or("direct").trim().to_ascii_lowercase();
        match raw.replace('-', "_").as_str() {
            "" | "none" | "direct" | "off" => Ok(Self::Direct),
            "socks" | "socks5" => Ok(Self::Socks5),
            "http" | "http_connect" | "connect" => Ok(Self::HttpConnect),
            "command" | "proxycommand" | "proxy_command" => Ok(Self::Command),
            _ => Err(OrbitError::invalid_argument("不支持的出站 SSH 代理模式")),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Socks5 => "socks5",
            Self::HttpConnect => "http_connect",
            Self::Command => "command",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    pub auth_value: SecretString,
    pub key_path: String,
    pub key_pass: SecretString,
    #[serde(default)]
    pub key_certificate: SecretString,
    #[serde(default)]
    pub totp_secret: SecretString,
    pub sudo_password: SecretString,
    #[serde(default)]
    pub proxy_password: SecretString,
}

impl Credentials {
    pub fn has_credential(&self) -> bool {
        !self.auth_value.is_empty()
            || !self.key_path.is_empty()
            || !self.key_pass.is_empty()
            || !self.totp_secret.is_empty()
    }

    pub fn has_sudo_password(&self) -> bool {
        !self.sudo_password.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostKeyState {
    pub fingerprint: String,
    pub algorithm: String,
    pub verified_at: i64,
}

impl HostKeyState {
    pub fn clear(&mut self) {
        self.fingerprint.clear();
        self.algorithm.clear();
        self.verified_at = 0;
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineStatus {
    #[default]
    Unchecked,
    Online,
    Offline,
}

impl MachineStatus {
    pub fn is_online(self) -> bool {
        self == Self::Online
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MachineStatusReport {
    pub status: MachineStatus,
    pub checked_at: Option<i64>,
    pub latency_ms: Option<u64>,
    pub refresh_error: Option<String>,
}

struct NormalizedOutboundProxy {
    mode: SshOutboundProxyMode,
    host: String,
    port: u16,
    username: String,
    password: SecretString,
    command: String,
}

fn normalize_outbound_proxy(
    mode: SshOutboundProxyMode,
    host: &str,
    port: u32,
    username: &str,
    password: SecretString,
    command: &str,
) -> Result<NormalizedOutboundProxy, OrbitError> {
    if mode == SshOutboundProxyMode::Direct {
        return Ok(NormalizedOutboundProxy {
            mode,
            host: String::new(),
            port: 0,
            username: String::new(),
            password: SecretString::default(),
            command: String::new(),
        });
    }
    match mode {
        SshOutboundProxyMode::Socks5 | SshOutboundProxyMode::HttpConnect => {
            let host = normalize_host(host)?;
            if host.chars().count() > MAX_PROXY_HOST_CHARS {
                return Err(OrbitError::invalid_argument("出站代理主机过长"));
            }
            let port = if port == 0 { 0 } else { normalize_port(port)? };
            let username = username.trim().to_owned();
            if username.chars().count() > MAX_PROXY_USERNAME_CHARS
                || username.chars().any(char::is_control)
            {
                return Err(OrbitError::invalid_argument("出站代理用户名无效"));
            }
            if password.char_len() > MAX_PASSWORD_CHARS
                || password.expose().chars().any(char::is_control)
            {
                return Err(OrbitError::invalid_argument("出站代理密码无效"));
            }
            if username.is_empty() != password.is_empty() {
                return Err(OrbitError::invalid_argument(
                    "出站代理用户名和密码必须同时配置",
                ));
            }
            Ok(NormalizedOutboundProxy {
                mode,
                host,
                port,
                username,
                password,
                command: String::new(),
            })
        }
        SshOutboundProxyMode::Command => {
            let command = command.trim();
            if command.is_empty()
                || command.chars().count() > MAX_PROXY_COMMAND_CHARS
                || command.chars().any(char::is_control)
            {
                return Err(OrbitError::invalid_argument(
                    "ProxyCommand 为空、过长或包含控制字符",
                ));
            }
            Ok(NormalizedOutboundProxy {
                mode,
                host: String::new(),
                port: 0,
                username: String::new(),
                password: SecretString::default(),
                command: command.to_owned(),
            })
        }
        SshOutboundProxyMode::Direct => unreachable!(),
    }
}

fn normalize_identity_agent(value: &str) -> Result<String, OrbitError> {
    let value = value.trim();
    if value.chars().count() > MAX_IDENTITY_AGENT_CHARS || value.chars().any(char::is_control) {
        return Err(OrbitError::invalid_argument("IdentityAgent 路径无效"));
    }
    Ok(value.to_owned())
}

pub fn normalize_totp_secret(value: &str) -> Result<String, OrbitError> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(String::new());
    }
    let mut normalized = String::with_capacity(value.len());
    let mut padding = 0usize;
    let mut saw_padding = false;
    for character in value.chars() {
        match character {
            ' ' | '-' => {}
            '=' => {
                saw_padding = true;
                padding += 1;
            }
            'A'..='Z' | 'a'..='z' | '2'..='7' if !saw_padding => {
                normalized.push(character.to_ascii_uppercase());
            }
            _ => {
                return Err(OrbitError::invalid_argument(
                    "TOTP 密钥必须是合法的 Base32 字符串",
                ));
            }
        }
    }
    let encoded_len = normalized.len();
    let valid_length = (16..=MAX_TOTP_SECRET_CHARS).contains(&encoded_len)
        && !matches!(encoded_len % 8, 1 | 3 | 6)
        && (padding == 0 || padding == (8 - encoded_len % 8) % 8);
    if !valid_length {
        return Err(OrbitError::invalid_argument("TOTP 密钥长度或填充无效"));
    }
    Ok(normalized)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MachineInput {
    pub name: Option<String>,
    pub host: Option<String>,
    pub port: Option<u32>,
    pub protocol: Option<String>,
    pub user: Option<String>,
    pub auth_method: Option<String>,
    pub auth_value: Option<SecretString>,
    pub key_path: Option<String>,
    pub key_pass: Option<SecretString>,
    pub key_certificate: Option<SecretString>,
    pub totp_secret: Option<SecretString>,
    pub proxy_jump: Option<String>,
    pub group_id: Option<String>,
    pub remark: Option<String>,
    pub is_top: Option<bool>,
    pub position: Option<i64>,
    pub tags: Option<Vec<String>>,
    pub server_alive_interval: Option<u32>,
    pub server_alive_count_max: Option<u32>,
    pub identities_only: Option<bool>,
    pub sudo_password: Option<SecretString>,
    pub login_shell: Option<String>,
    pub outbound_proxy_mode: Option<String>,
    pub outbound_proxy_host: Option<String>,
    pub outbound_proxy_port: Option<u32>,
    pub outbound_proxy_username: Option<String>,
    pub outbound_proxy_password: Option<SecretString>,
    pub outbound_proxy_command: Option<String>,
    pub identity_agent: Option<String>,
    pub forward_agent: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub id: MachineId,
    pub name: String,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub protocol: MachineProtocol,
    pub user: String,
    pub auth_method: AuthMethod,
    pub credentials: Credentials,
    pub proxy_jump: ProxyJump,
    pub host_key: HostKeyState,
    pub status: MachineStatus,
    pub last_checked_at: Option<i64>,
    pub latency_ms: Option<u64>,
    pub refresh_error: String,
    pub group_id: String,
    pub remark: String,
    pub is_top: bool,
    pub position: i64,
    pub tags: Vec<String>,
    pub server_alive_interval: u32,
    pub server_alive_count_max: u32,
    pub identities_only: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub login_shell: String,
    #[serde(default)]
    pub outbound_proxy_mode: SshOutboundProxyMode,
    #[serde(default)]
    pub outbound_proxy_host: String,
    #[serde(default)]
    pub outbound_proxy_port: u16,
    #[serde(default)]
    pub outbound_proxy_username: String,
    #[serde(default)]
    pub outbound_proxy_command: String,
    #[serde(default)]
    pub identity_agent: String,
    #[serde(default)]
    pub forward_agent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectionChange {
    pub changed: bool,
    pub target_changed: bool,
    pub identity_changed: bool,
    pub credentials_changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicMachine {
    pub id: MachineId,
    pub name: String,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub protocol: MachineProtocol,
    pub user: String,
    pub auth_method: AuthMethod,
    pub proxy_jump: ProxyJump,
    pub host_key: HostKeyState,
    pub status: MachineStatus,
    pub online: bool,
    pub last_checked_at: Option<i64>,
    pub latency_ms: Option<u64>,
    pub refresh_error: String,
    pub group_id: String,
    pub remark: String,
    pub is_top: bool,
    pub position: i64,
    pub tags: Vec<String>,
    pub server_alive_interval: u32,
    pub server_alive_count_max: u32,
    pub identities_only: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub has_credential: bool,
    pub has_sudo_password: bool,
    pub login_shell: String,
    #[serde(default)]
    pub outbound_proxy_mode: SshOutboundProxyMode,
    #[serde(default)]
    pub outbound_proxy_host: String,
    #[serde(default)]
    pub outbound_proxy_port: u16,
    #[serde(default)]
    pub outbound_proxy_username: String,
    #[serde(default)]
    pub outbound_proxy_command: String,
    #[serde(default)]
    pub identity_agent: String,
    #[serde(default)]
    pub forward_agent: bool,
    #[serde(default)]
    pub has_proxy_password: bool,
    #[serde(default)]
    pub has_key_certificate: bool,
    #[serde(default)]
    pub key_certificate: String,
    #[serde(default)]
    pub has_totp_secret: bool,
}

impl Machine {
    pub fn create(id: MachineId, input: MachineInput, now: i64) -> Result<Self, OrbitError> {
        let protocol = MachineProtocol::parse(input.protocol.as_deref())?;
        let host = normalize_host(input.host.as_deref().unwrap_or(""))?;
        let port = normalize_port(
            input
                .port
                .unwrap_or_else(|| u32::from(protocol.default_port())),
        )?;
        let user = normalize_user(input.user.as_deref().unwrap_or("root"))?;
        let auth_method = AuthMethod::parse(input.auth_method.as_deref())?;
        validate_protocol_auth(protocol, auth_method)?;
        let proxy_jump = ProxyJump::parse(input.proxy_jump.as_deref().unwrap_or(""))?;
        let proxy_mode = if protocol == MachineProtocol::Ssh {
            SshOutboundProxyMode::parse(input.outbound_proxy_mode.as_deref())?
        } else {
            SshOutboundProxyMode::Direct
        };
        let outbound_proxy = normalize_outbound_proxy(
            proxy_mode,
            input.outbound_proxy_host.as_deref().unwrap_or(""),
            input.outbound_proxy_port.unwrap_or(0),
            input.outbound_proxy_username.as_deref().unwrap_or(""),
            input.outbound_proxy_password.unwrap_or_default(),
            input.outbound_proxy_command.as_deref().unwrap_or(""),
        )?;
        if outbound_proxy.mode != SshOutboundProxyMode::Direct && !proxy_jump.is_empty() {
            return Err(OrbitError::invalid_argument(
                "出站代理与 ProxyJump 不能同时配置",
            ));
        }
        let identity_agent = if protocol == MachineProtocol::Ssh {
            normalize_identity_agent(input.identity_agent.as_deref().unwrap_or(""))?
        } else {
            String::new()
        };

        let credentials = Credentials {
            auth_value: if matches!(
                auth_method,
                AuthMethod::Password | AuthMethod::Key | AuthMethod::KeyboardInteractive
            ) {
                input.auth_value.unwrap_or_default()
            } else {
                SecretString::default()
            },
            key_path: if auth_method == AuthMethod::Key {
                input
                    .key_path
                    .map(|value| value.trim().to_owned())
                    .unwrap_or_default()
            } else {
                String::new()
            },
            key_pass: if auth_method == AuthMethod::Key {
                input.key_pass.unwrap_or_default()
            } else {
                SecretString::default()
            },
            key_certificate: if auth_method == AuthMethod::Key {
                input.key_certificate.unwrap_or_default()
            } else {
                SecretString::default()
            },
            totp_secret: if auth_method == AuthMethod::KeyboardInteractive {
                match input.totp_secret {
                    Some(value) => SecretString::from(normalize_totp_secret(value.expose())?),
                    None => SecretString::default(),
                }
            } else {
                SecretString::default()
            },
            sudo_password: input.sudo_password.unwrap_or_default(),
            proxy_password: outbound_proxy.password,
        };
        if credentials.key_certificate.char_len() > 64 * 1024
            || credentials.key_certificate.expose().contains('\0')
        {
            return Err(OrbitError::invalid_argument("OpenSSH 用户证书无效或过长"));
        }

        Ok(Self {
            id,
            name: input.name.unwrap_or_default().trim().to_owned(),
            host,
            port,
            protocol,
            user,
            auth_method,
            credentials,
            proxy_jump,
            host_key: HostKeyState::default(),
            status: MachineStatus::Unchecked,
            last_checked_at: None,
            latency_ms: None,
            refresh_error: String::new(),
            group_id: input.group_id.unwrap_or_default(),
            remark: input.remark.unwrap_or_default(),
            is_top: input.is_top.unwrap_or(false),
            position: input.position.unwrap_or(0),
            tags: normalize_tags(input.tags.unwrap_or_default())?,
            server_alive_interval: normalize_server_alive_interval(
                input.server_alive_interval.unwrap_or(0),
            )?,
            server_alive_count_max: normalize_server_alive_count_max(
                input.server_alive_count_max.unwrap_or(3),
            )?,
            identities_only: input.identities_only.unwrap_or(false),
            created_at: now,
            updated_at: now,
            login_shell: input.login_shell.unwrap_or_default(),
            outbound_proxy_mode: outbound_proxy.mode,
            outbound_proxy_host: outbound_proxy.host,
            outbound_proxy_port: outbound_proxy.port,
            outbound_proxy_username: outbound_proxy.username,
            outbound_proxy_command: outbound_proxy.command,
            identity_agent,
            forward_agent: protocol == MachineProtocol::Ssh && input.forward_agent.unwrap_or(false),
        })
    }

    pub fn apply_input(
        &mut self,
        input: MachineInput,
        now: i64,
    ) -> Result<ConnectionChange, OrbitError> {
        let previous = self.clone();
        let mut next = self.clone();

        if let Some(name) = input.name {
            next.name = name.trim().to_owned();
        }
        if let Some(host) = input.host {
            next.host = normalize_host(&host)?;
        }
        if let Some(port) = input.port {
            next.port = normalize_port(port)?;
        }
        if let Some(user) = input.user {
            next.user = normalize_user(&user)?;
        }

        let next_protocol = match input.protocol.as_deref() {
            Some(value) => MachineProtocol::parse(Some(value))?,
            None => next.protocol,
        };
        let explicit_auth_method = input.auth_method.is_some();
        let mut next_auth_method = match input.auth_method.as_deref() {
            Some(value) => AuthMethod::parse(Some(value))?,
            None => next.auth_method,
        };
        if next_protocol != MachineProtocol::Ssh {
            if explicit_auth_method && next_auth_method != AuthMethod::Password {
                return Err(non_ssh_auth_error());
            }
            next_auth_method = AuthMethod::Password;
        }
        validate_protocol_auth(next_protocol, next_auth_method)?;
        let same_kind = previous.auth_method == next_auth_method;
        match next_auth_method {
            AuthMethod::Agent => {
                next.credentials.auth_value = SecretString::default();
                next.credentials.key_path.clear();
                next.credentials.key_pass = SecretString::default();
                next.credentials.key_certificate = SecretString::default();
                next.credentials.totp_secret = SecretString::default();
            }
            AuthMethod::Password => {
                if let Some(value) = input.auth_value {
                    next.credentials.auth_value = value;
                } else if !same_kind {
                    next.credentials.auth_value = SecretString::default();
                }
                next.credentials.key_path.clear();
                next.credentials.key_pass = SecretString::default();
                next.credentials.key_certificate = SecretString::default();
                next.credentials.totp_secret = SecretString::default();
            }
            AuthMethod::KeyboardInteractive => {
                if let Some(value) = input.auth_value {
                    next.credentials.auth_value = value;
                } else if !same_kind {
                    next.credentials.auth_value = SecretString::default();
                }
                next.credentials.key_path.clear();
                next.credentials.key_pass = SecretString::default();
                next.credentials.key_certificate = SecretString::default();
                if let Some(value) = input.totp_secret {
                    next.credentials.totp_secret =
                        SecretString::from(normalize_totp_secret(value.expose())?);
                } else if !same_kind {
                    next.credentials.totp_secret = SecretString::default();
                }
            }
            AuthMethod::Key => {
                if let Some(value) = input.auth_value {
                    next.credentials.auth_value = value;
                } else if !same_kind {
                    next.credentials.auth_value = SecretString::default();
                }
                if let Some(value) = input.key_path {
                    next.credentials.key_path = value.trim().to_owned();
                } else if !same_kind {
                    next.credentials.key_path.clear();
                }
                if let Some(value) = input.key_pass {
                    next.credentials.key_pass = value;
                } else if !same_kind {
                    next.credentials.key_pass = SecretString::default();
                }
                if let Some(value) = input.key_certificate {
                    next.credentials.key_certificate = value;
                } else if !same_kind {
                    next.credentials.key_certificate = SecretString::default();
                }
                next.credentials.totp_secret = SecretString::default();
            }
        }
        if next.credentials.key_certificate.char_len() > 64 * 1024
            || next.credentials.key_certificate.expose().contains('\0')
        {
            return Err(OrbitError::invalid_argument("OpenSSH 用户证书无效或过长"));
        }
        next.auth_method = next_auth_method;
        next.protocol = next_protocol;

        if let Some(proxy_jump) = input.proxy_jump {
            next.proxy_jump = ProxyJump::parse(&proxy_jump)?;
        }
        if next.protocol == MachineProtocol::Ssh {
            let proxy_mode = match input.outbound_proxy_mode.as_deref() {
                Some(value) => SshOutboundProxyMode::parse(Some(value))?,
                None => next.outbound_proxy_mode,
            };
            let outbound_proxy = normalize_outbound_proxy(
                proxy_mode,
                input
                    .outbound_proxy_host
                    .as_deref()
                    .unwrap_or(&next.outbound_proxy_host),
                input
                    .outbound_proxy_port
                    .unwrap_or(u32::from(next.outbound_proxy_port)),
                input
                    .outbound_proxy_username
                    .as_deref()
                    .unwrap_or(&next.outbound_proxy_username),
                input
                    .outbound_proxy_password
                    .unwrap_or_else(|| next.credentials.proxy_password.clone()),
                input
                    .outbound_proxy_command
                    .as_deref()
                    .unwrap_or(&next.outbound_proxy_command),
            )?;
            if outbound_proxy.mode != SshOutboundProxyMode::Direct && !next.proxy_jump.is_empty() {
                return Err(OrbitError::invalid_argument(
                    "出站代理与 ProxyJump 不能同时配置",
                ));
            }
            next.outbound_proxy_mode = outbound_proxy.mode;
            next.outbound_proxy_host = outbound_proxy.host;
            next.outbound_proxy_port = outbound_proxy.port;
            next.outbound_proxy_username = outbound_proxy.username;
            next.outbound_proxy_command = outbound_proxy.command;
            next.credentials.proxy_password = outbound_proxy.password;
            if let Some(identity_agent) = input.identity_agent {
                next.identity_agent = normalize_identity_agent(&identity_agent)?;
            }
            if let Some(forward_agent) = input.forward_agent {
                next.forward_agent = forward_agent;
            }
        } else {
            next.outbound_proxy_mode = SshOutboundProxyMode::Direct;
            next.outbound_proxy_host.clear();
            next.outbound_proxy_port = 0;
            next.outbound_proxy_username.clear();
            next.outbound_proxy_command.clear();
            next.credentials.proxy_password = SecretString::default();
            next.identity_agent.clear();
            next.forward_agent = false;
        }
        if let Some(group_id) = input.group_id {
            next.group_id = group_id;
        }
        if let Some(remark) = input.remark {
            next.remark = remark;
        }
        if let Some(is_top) = input.is_top {
            next.is_top = is_top;
        }
        if let Some(position) = input.position {
            next.position = position;
        }
        if let Some(tags) = input.tags {
            next.tags = normalize_tags(tags)?;
        }
        if let Some(interval) = input.server_alive_interval {
            next.server_alive_interval = normalize_server_alive_interval(interval)?;
        }
        if let Some(count_max) = input.server_alive_count_max {
            next.server_alive_count_max = normalize_server_alive_count_max(count_max)?;
        }
        if let Some(identities_only) = input.identities_only {
            next.identities_only = identities_only;
        }
        if let Some(sudo_password) = input.sudo_password {
            next.credentials.sudo_password = sudo_password;
        }
        if let Some(login_shell) = input.login_shell {
            next.login_shell = login_shell.trim().to_owned();
        }
        next.validate_password_length()?;

        let target_changed = previous.protocol != next.protocol
            || previous.host != next.host
            || previous.port != next.port
            || previous.proxy_jump != next.proxy_jump;
        let routing_changed = previous.outbound_proxy_mode != next.outbound_proxy_mode
            || previous.outbound_proxy_host != next.outbound_proxy_host
            || previous.outbound_proxy_port != next.outbound_proxy_port
            || previous.outbound_proxy_username != next.outbound_proxy_username
            || previous.outbound_proxy_command != next.outbound_proxy_command;
        let identity_changed = previous.user != next.user
            || previous.auth_method != next.auth_method
            || previous.identity_agent != next.identity_agent
            || previous.forward_agent != next.forward_agent;
        let credentials_changed = previous.credentials.auth_value != next.credentials.auth_value
            || previous.credentials.key_path != next.credentials.key_path
            || previous.credentials.key_pass != next.credentials.key_pass
            || previous.credentials.key_certificate != next.credentials.key_certificate
            || previous.credentials.totp_secret != next.credentials.totp_secret
            || previous.credentials.proxy_password != next.credentials.proxy_password;
        let changed = target_changed || routing_changed || identity_changed || credentials_changed;

        if target_changed || next.protocol != MachineProtocol::Ssh {
            next.host_key.clear();
        }
        if changed {
            next.clear_status();
        }
        next.updated_at = now;
        *self = next;

        Ok(ConnectionChange {
            changed,
            target_changed,
            identity_changed,
            credentials_changed,
        })
    }

    pub fn apply_status_report(&mut self, report: MachineStatusReport, now: i64) {
        self.status = report.status;
        match report.status {
            MachineStatus::Unchecked => self.clear_status(),
            MachineStatus::Online => {
                self.last_checked_at =
                    Some(report.checked_at.filter(|value| *value > 0).unwrap_or(now));
                self.latency_ms = report.latency_ms;
                self.refresh_error.clear();
            }
            MachineStatus::Offline => {
                self.last_checked_at =
                    Some(report.checked_at.filter(|value| *value > 0).unwrap_or(now));
                self.latency_ms = report.latency_ms;
                let message = report
                    .refresh_error
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or("主机探测失败");
                self.refresh_error = message.chars().take(MAX_STATUS_ERROR_CHARS).collect();
            }
        }
    }

    pub fn validate_for_connection(&self) -> Result<(), OrbitError> {
        validate_protocol_auth(self.protocol, self.auth_method)?;
        if self.protocol != MachineProtocol::Ssh {
            if self.protocol == MachineProtocol::Telnet {
                return Ok(());
            }
            if self.credentials.auth_value.is_empty() {
                return Err(OrbitError::invalid_argument("缺少登录密码"));
            }
            return self.validate_password_length();
        }
        let _ = normalize_outbound_proxy(
            self.outbound_proxy_mode,
            &self.outbound_proxy_host,
            u32::from(self.outbound_proxy_port),
            &self.outbound_proxy_username,
            self.credentials.proxy_password.clone(),
            &self.outbound_proxy_command,
        )?;
        if self.outbound_proxy_mode != SshOutboundProxyMode::Direct && !self.proxy_jump.is_empty() {
            return Err(OrbitError::invalid_argument(
                "出站代理与 ProxyJump 不能同时配置",
            ));
        }
        let _ = normalize_identity_agent(&self.identity_agent)?;
        match self.auth_method {
            AuthMethod::Password => {
                if self.credentials.auth_value.is_empty() {
                    return Err(OrbitError::invalid_argument("缺少登录密码"));
                }
                self.validate_password_length()
            }
            AuthMethod::Key => {
                if self.credentials.auth_value.is_empty() && self.credentials.key_path.is_empty() {
                    return Err(OrbitError::invalid_argument("缺少私钥内容或私钥文件路径"));
                }
                if self.credentials.key_certificate.char_len() > 64 * 1024
                    || self.credentials.key_certificate.expose().contains('\0')
                {
                    return Err(OrbitError::invalid_argument("OpenSSH 用户证书无效或过长"));
                }
                Ok(())
            }
            AuthMethod::Agent => Ok(()),
            AuthMethod::KeyboardInteractive => {
                self.validate_password_length()?;
                let _ = normalize_totp_secret(self.credentials.totp_secret.expose())?;
                Ok(())
            }
        }
    }

    pub fn public_view(&self) -> PublicMachine {
        PublicMachine {
            id: self.id.clone(),
            name: self.name.clone(),
            host: self.host.clone(),
            port: self.port,
            protocol: self.protocol,
            user: self.user.clone(),
            auth_method: self.auth_method,
            proxy_jump: self.proxy_jump.clone(),
            host_key: self.host_key.clone(),
            status: self.status,
            online: self.status.is_online(),
            last_checked_at: self.last_checked_at,
            latency_ms: self.latency_ms,
            refresh_error: self.refresh_error.clone(),
            group_id: self.group_id.clone(),
            remark: self.remark.clone(),
            is_top: self.is_top,
            position: self.position,
            tags: self.tags.clone(),
            server_alive_interval: self.server_alive_interval,
            server_alive_count_max: self.server_alive_count_max,
            identities_only: self.identities_only,
            created_at: self.created_at,
            updated_at: self.updated_at,
            has_credential: self.credentials.has_credential(),
            has_sudo_password: self.credentials.has_sudo_password(),
            login_shell: self.login_shell.clone(),
            outbound_proxy_mode: self.outbound_proxy_mode,
            outbound_proxy_host: self.outbound_proxy_host.clone(),
            outbound_proxy_port: self.outbound_proxy_port,
            outbound_proxy_username: self.outbound_proxy_username.clone(),
            outbound_proxy_command: self.outbound_proxy_command.clone(),
            identity_agent: self.identity_agent.clone(),
            forward_agent: self.forward_agent,
            has_proxy_password: !self.credentials.proxy_password.is_empty(),
            has_key_certificate: !self.credentials.key_certificate.is_empty(),
            key_certificate: self.credentials.key_certificate.expose().to_owned(),
            has_totp_secret: !self.credentials.totp_secret.is_empty(),
        }
    }

    fn validate_password_length(&self) -> Result<(), OrbitError> {
        if self.credentials.auth_value.char_len() <= MAX_PASSWORD_CHARS {
            return Ok(());
        }
        match self.auth_method {
            AuthMethod::Password => Err(OrbitError::invalid_argument("登录密码过长")),
            AuthMethod::KeyboardInteractive => {
                Err(OrbitError::invalid_argument("键盘交互回退密码过长"))
            }
            AuthMethod::Key | AuthMethod::Agent => Ok(()),
        }
    }

    fn clear_status(&mut self) {
        self.status = MachineStatus::Unchecked;
        self.last_checked_at = None;
        self.latency_ms = None;
        self.refresh_error.clear();
    }
}

fn non_ssh_auth_error() -> OrbitError {
    OrbitError::invalid_argument("该主机协议仅支持密码认证")
}

fn validate_protocol_auth(
    protocol: MachineProtocol,
    auth_method: AuthMethod,
) -> Result<(), OrbitError> {
    if protocol != MachineProtocol::Ssh && auth_method != AuthMethod::Password {
        return Err(non_ssh_auth_error());
    }
    Ok(())
}

pub fn normalize_tags(
    tags: impl IntoIterator<Item = impl AsRef<str>>,
) -> Result<Vec<String>, OrbitError> {
    let mut normalized = Vec::new();
    let mut seen = Vec::new();
    for raw in tags {
        let tag = raw.as_ref().trim();
        if tag.is_empty() {
            continue;
        }
        if tag.chars().count() > MAX_TAG_CHARS
            || tag
                .chars()
                .any(|character| character.is_control() || matches!(character, ',' | ';' | '|'))
        {
            return Err(OrbitError::invalid_argument(format!("标签格式无效：{tag}")));
        }
        let folded = tag.to_lowercase();
        if seen.iter().any(|existing| existing == &folded) {
            continue;
        }
        if normalized.len() >= MAX_TAGS {
            return Err(OrbitError::invalid_argument(format!(
                "每个节点最多支持 {MAX_TAGS} 个标签"
            )));
        }
        seen.push(folded);
        normalized.push(tag.to_owned());
    }
    Ok(normalized)
}

pub fn normalize_server_alive_interval(seconds: u32) -> Result<u32, OrbitError> {
    if seconds > MAX_SERVER_ALIVE_INTERVAL_SECONDS {
        return Err(OrbitError::invalid_argument(format!(
            "连接保活间隔不能超过 {MAX_SERVER_ALIVE_INTERVAL_SECONDS} 秒"
        )));
    }
    Ok(seconds)
}

pub fn normalize_server_alive_count_max(count: u32) -> Result<u32, OrbitError> {
    if count == 0 || count > MAX_SERVER_ALIVE_COUNT_MAX {
        return Err(OrbitError::invalid_argument(format!(
            "连接保活次数必须在 1-{MAX_SERVER_ALIVE_COUNT_MAX} 之间"
        )));
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn password_input() -> MachineInput {
        MachineInput {
            name: Some("  Production  ".to_owned()),
            host: Some("192.0.2.10".to_owned()),
            port: Some(2222),
            user: Some("ops".to_owned()),
            auth_method: Some("pass".to_owned()),
            auth_value: Some("super-secret-password".into()),
            sudo_password: Some("sudo-secret".into()),
            ..MachineInput::default()
        }
    }

    fn machine() -> Machine {
        Machine::create(
            MachineId::parse("machine-a").expect("id"),
            password_input(),
            1_000,
        )
        .expect("machine")
    }

    #[test]
    fn create_normalizes_auth_aliases_and_redacts_debug_output() {
        let machine = machine();
        assert_eq!(machine.name, "Production");
        assert_eq!(machine.auth_method, AuthMethod::Password);
        assert_eq!(machine.port, 2222);
        assert_eq!(machine.created_at, 1_000);
        assert_eq!(machine.status, MachineStatus::Unchecked);

        let debug = format!("{machine:?}");
        assert!(!debug.contains("super-secret-password"));
        assert!(!debug.contains("sudo-secret"));
        assert!(debug.contains("[REDACTED]"));

        let public_json =
            serde_json::to_string(&machine.public_view()).expect("serialize public machine");
        assert!(!public_json.contains("super-secret-password"));
        assert!(!public_json.contains("sudo-secret"));
        assert!(public_json.contains("\"has_credential\":true"));
        assert!(public_json.contains("\"has_sudo_password\":true"));
    }

    #[test]
    fn tags_and_connection_keepalive_are_normalized_and_validated() {
        let mut input = password_input();
        input.tags = Some(vec![
            " prod ".to_owned(),
            "Web".to_owned(),
            "PROD".to_owned(),
            String::new(),
        ]);
        input.server_alive_interval = Some(30);
        input.server_alive_count_max = Some(4);
        input.identities_only = Some(true);
        let mut machine =
            Machine::create(MachineId::parse("machine-a").expect("id"), input, 1).expect("create");
        assert_eq!(machine.tags, vec!["prod".to_owned(), "Web".to_owned()]);
        assert_eq!(machine.server_alive_interval, 30);
        assert_eq!(machine.server_alive_count_max, 4);
        assert!(machine.identities_only);
        assert_eq!(machine.public_view().tags, machine.tags);

        machine
            .apply_input(
                MachineInput {
                    tags: Some(vec!["db".to_owned(), "DB".to_owned()]),
                    server_alive_interval: Some(0),
                    server_alive_count_max: Some(7),
                    identities_only: Some(false),
                    ..MachineInput::default()
                },
                2,
            )
            .expect("update metadata");
        assert_eq!(machine.tags, vec!["db".to_owned()]);
        assert_eq!(machine.server_alive_interval, 0);
        assert_eq!(machine.server_alive_count_max, 7);
        assert!(!machine.identities_only);

        assert!(normalize_tags(["bad;tag"]).is_err());
        assert!(normalize_server_alive_interval(86_401).is_err());
        assert!(normalize_server_alive_count_max(0).is_err());
        assert!(normalize_server_alive_count_max(101).is_err());
        assert!(normalize_tags((0..21).map(|index| format!("tag-{index}"))).is_err());
    }

    #[test]
    fn key_aliases_and_required_connection_credentials_are_enforced() {
        for alias in ["key", "publickey", "private_key"] {
            let input = MachineInput {
                host: Some("host.example".to_owned()),
                auth_method: Some(alias.to_owned()),
                key_path: Some(" /tmp/id_ed25519 ".to_owned()),
                ..MachineInput::default()
            };
            let machine =
                Machine::create(MachineId::parse("m").expect("id"), input, 1).expect("key input");
            assert_eq!(machine.auth_method, AuthMethod::Key);
            assert_eq!(machine.credentials.key_path, "/tmp/id_ed25519");
            machine.validate_for_connection().expect("key path");
        }

        let empty_password = Machine::create(
            MachineId::parse("m").expect("id"),
            MachineInput {
                host: Some("host.example".to_owned()),
                ..MachineInput::default()
            },
            1,
        )
        .expect("draft allowed");
        assert_eq!(
            empty_password
                .validate_for_connection()
                .expect_err("password required")
                .message,
            "缺少登录密码"
        );
        assert_eq!(
            Machine::create(
                MachineId::parse("m").expect("id"),
                MachineInput {
                    host: Some("host.example".to_owned()),
                    auth_method: Some("unknown".to_owned()),
                    ..MachineInput::default()
                },
                1,
            )
            .expect_err("unknown auth")
            .code,
            crate::ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn password_replacement_preserves_missing_fields_and_supports_explicit_clear() {
        let mut machine = machine();
        let change = machine
            .apply_input(
                MachineInput {
                    remark: Some("updated".to_owned()),
                    ..MachineInput::default()
                },
                2_000,
            )
            .expect("update");
        assert!(!change.changed);
        assert_eq!(
            machine.credentials.auth_value.expose(),
            "super-secret-password"
        );

        let change = machine
            .apply_input(
                MachineInput {
                    auth_value: Some(SecretString::default()),
                    ..MachineInput::default()
                },
                2_100,
            )
            .expect("clear password");
        assert!(change.changed);
        assert!(change.credentials_changed);
        assert!(machine.credentials.auth_value.is_empty());
    }

    #[test]
    fn auth_kind_change_clears_other_credential_kind() {
        let mut machine = machine();
        let change = machine
            .apply_input(
                MachineInput {
                    auth_method: Some("publickey".to_owned()),
                    auth_value: Some("PRIVATE KEY BODY".into()),
                    key_path: Some("/tmp/id_rsa".to_owned()),
                    key_pass: Some("key-pass".into()),
                    ..MachineInput::default()
                },
                2_000,
            )
            .expect("switch to key");
        assert!(change.changed);
        assert_eq!(machine.auth_method, AuthMethod::Key);
        assert_eq!(machine.credentials.auth_value.expose(), "PRIVATE KEY BODY");
        assert_eq!(machine.credentials.key_path, "/tmp/id_rsa");

        machine
            .apply_input(
                MachineInput {
                    auth_method: Some("password".to_owned()),
                    auth_value: Some("new-password".into()),
                    ..MachineInput::default()
                },
                2_100,
            )
            .expect("switch to password");
        assert_eq!(machine.auth_method, AuthMethod::Password);
        assert_eq!(machine.credentials.auth_value.expose(), "new-password");
        assert!(machine.credentials.key_path.is_empty());
        assert!(machine.credentials.key_pass.is_empty());
    }

    #[test]
    fn agent_and_keyboard_interactive_aliases_and_serde_are_supported() {
        for alias in [
            "agent",
            "publickey_agent",
            "public_key_agent",
            "publickey-agent",
            "SSH-Agent",
        ] {
            assert_eq!(
                AuthMethod::parse(Some(alias)).expect("agent alias"),
                AuthMethod::Agent
            );
        }
        for alias in [
            "interactive",
            "keyboard_interactive",
            "keyboard-interactive",
            "kbd_interactive",
            "mfa",
            "MFA",
        ] {
            assert_eq!(
                AuthMethod::parse(Some(alias)).expect("interactive alias"),
                AuthMethod::KeyboardInteractive
            );
        }
        assert_eq!(AuthMethod::Agent.as_str(), "agent");
        assert_eq!(
            AuthMethod::KeyboardInteractive.as_str(),
            "keyboard_interactive"
        );
        assert_eq!(
            serde_json::from_str::<AuthMethod>("\"publickey_agent\"").expect("serde alias"),
            AuthMethod::Agent
        );
        assert_eq!(
            serde_json::from_str::<AuthMethod>("\"mfa\"").expect("serde alias"),
            AuthMethod::KeyboardInteractive
        );
        assert_eq!(
            serde_json::to_string(&AuthMethod::KeyboardInteractive).expect("serde canonical"),
            "\"keyboard_interactive\""
        );
    }

    #[test]
    fn agent_needs_no_secret_and_drops_unrelated_credentials() {
        let mut machine = Machine::create(
            MachineId::parse("agent-machine").expect("id"),
            MachineInput {
                host: Some("host.example".to_owned()),
                auth_method: Some("publickey_agent".to_owned()),
                auth_value: Some("must-not-persist".into()),
                key_path: Some("/tmp/ignored-key".to_owned()),
                key_pass: Some("must-not-persist-pass".into()),
                ..MachineInput::default()
            },
            10,
        )
        .expect("agent machine");
        assert_eq!(machine.auth_method, AuthMethod::Agent);
        assert!(machine.credentials.auth_value.is_empty());
        assert!(machine.credentials.key_path.is_empty());
        assert!(machine.credentials.key_pass.is_empty());
        assert!(!machine.credentials.has_credential());
        machine
            .validate_for_connection()
            .expect("agent requires no secret");
        assert!(!format!("{machine:?}").contains("must-not-persist"));

        let change = machine
            .apply_input(
                MachineInput {
                    auth_value: Some("ignored-again".into()),
                    key_path: Some("/tmp/ignored".to_owned()),
                    ..MachineInput::default()
                },
                20,
            )
            .expect("agent update");
        assert!(!change.changed);
        assert!(machine.credentials.auth_value.is_empty());
        assert!(machine.credentials.key_path.is_empty());
    }

    #[test]
    fn keyboard_interactive_keeps_only_optional_password_fallback() {
        let mut machine = Machine::create(
            MachineId::parse("mfa-machine").expect("id"),
            MachineInput {
                host: Some("host.example".to_owned()),
                auth_method: Some("mfa".to_owned()),
                auth_value: Some("fallback-password".into()),
                key_path: Some("/tmp/ignored".to_owned()),
                key_pass: Some("ignored-passphrase".into()),
                ..MachineInput::default()
            },
            10,
        )
        .expect("mfa machine");
        assert_eq!(machine.auth_method, AuthMethod::KeyboardInteractive);
        assert_eq!(machine.credentials.auth_value.expose(), "fallback-password");
        assert!(machine.credentials.key_path.is_empty());
        assert!(machine.credentials.key_pass.is_empty());
        machine
            .validate_for_connection()
            .expect("fallback password is optional");

        machine
            .apply_input(MachineInput::default(), 20)
            .expect("unchanged update");
        assert_eq!(machine.credentials.auth_value.expose(), "fallback-password");

        machine
            .apply_input(
                MachineInput {
                    auth_value: Some(SecretString::default()),
                    ..MachineInput::default()
                },
                30,
            )
            .expect("clear fallback");
        assert!(machine.credentials.auth_value.is_empty());
        machine
            .validate_for_connection()
            .expect("MFA can still prompt interactively");

        machine
            .apply_input(
                MachineInput {
                    auth_method: Some("agent".to_owned()),
                    auth_value: Some("stale".into()),
                    ..MachineInput::default()
                },
                40,
            )
            .expect("switch to agent");
        assert_eq!(machine.auth_method, AuthMethod::Agent);
        assert!(machine.credentials.auth_value.is_empty());
    }

    #[test]
    fn keyboard_interactive_totp_is_normalized_encrypted_only_in_credentials_and_preserved() {
        for valid in ["jbsw y3dp-ehpk 3pxp", "JBSWY3DPEHPK3PXP"] {
            assert_eq!(
                normalize_totp_secret(valid).expect("normalize"),
                "JBSWY3DPEHPK3PXP"
            );
        }
        for invalid in [
            "",
            "short",
            "JBSWY3DPEHPK3PXP=",
            "JBSWY3DPEHPK3PXPA===",
            "JBSWY3DPEHPK3PX0",
            "JBSWY3DPEHPK3PXP!!!!!!!!!!!!!!!!",
        ] {
            if invalid.is_empty() {
                assert_eq!(normalize_totp_secret(invalid).expect("empty clears"), "");
            } else {
                assert!(normalize_totp_secret(invalid).is_err());
            }
        }

        let mut machine = Machine::create(
            MachineId::parse("totp-machine").expect("id"),
            MachineInput {
                host: Some("totp.example".to_owned()),
                auth_method: Some("mfa".to_owned()),
                totp_secret: Some("jbsw y3dp-ehpk 3pxp".into()),
                key_pass: Some("ignored-passphrase".into()),
                ..MachineInput::default()
            },
            10,
        )
        .expect("totp machine");
        assert_eq!(machine.credentials.totp_secret.expose(), "JBSWY3DPEHPK3PXP");
        assert!(machine.credentials.key_pass.is_empty());
        assert!(machine.credentials.has_credential());
        assert!(machine.public_view().has_totp_secret);
        assert!(machine.public_view().has_credential);
        assert!(!format!("{machine:?}").contains("JBSWY3DPEHPK3PXP"));
        machine.validate_for_connection().expect("OTP-only MFA");

        machine
            .apply_input(MachineInput::default(), 20)
            .expect("preserve TOTP");
        assert_eq!(machine.credentials.totp_secret.expose(), "JBSWY3DPEHPK3PXP");

        let change = machine
            .apply_input(
                MachineInput {
                    totp_secret: Some(SecretString::default()),
                    ..MachineInput::default()
                },
                30,
            )
            .expect("clear TOTP");
        assert!(change.credentials_changed);
        assert!(machine.credentials.totp_secret.is_empty());
        assert!(!machine.public_view().has_totp_secret);

        machine.credentials.totp_secret = "JBSWY3DPEHPK3PXP".into();
        machine
            .apply_input(
                MachineInput {
                    auth_method: Some("password".to_owned()),
                    auth_value: Some("password".into()),
                    ..MachineInput::default()
                },
                40,
            )
            .expect("switch to password");
        assert!(machine.credentials.totp_secret.is_empty());
    }

    #[test]
    fn target_changes_clear_host_trust_while_identity_changes_keep_it() {
        let mut machine = machine();
        machine.host_key = HostKeyState {
            fingerprint: "SHA256:trusted".to_owned(),
            algorithm: "ssh-ed25519".to_owned(),
            verified_at: 900,
        };
        machine.apply_status_report(
            MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(1_100),
                latency_ms: Some(24),
                refresh_error: None,
            },
            1_500,
        );

        let identity_change = machine
            .apply_input(
                MachineInput {
                    user: Some("deploy".to_owned()),
                    ..MachineInput::default()
                },
                2_000,
            )
            .expect("identity update");
        assert!(identity_change.changed);
        assert!(!identity_change.target_changed);
        assert_eq!(machine.status, MachineStatus::Unchecked);
        assert_eq!(machine.host_key.fingerprint, "SHA256:trusted");

        machine.host_key = HostKeyState {
            fingerprint: "SHA256:trusted".to_owned(),
            algorithm: "ssh-ed25519".to_owned(),
            verified_at: 900,
        };
        let target_change = machine
            .apply_input(
                MachineInput {
                    proxy_jump: Some("ops@jump.example:2222".to_owned()),
                    ..MachineInput::default()
                },
                2_100,
            )
            .expect("target update");
        assert!(target_change.target_changed);
        assert!(machine.host_key.fingerprint.is_empty());
        assert_eq!(machine.host_key.verified_at, 0);
    }

    #[test]
    fn labels_and_sudo_password_do_not_reset_online_status() {
        let mut machine = machine();
        machine.apply_status_report(
            MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(1_500),
                latency_ms: Some(12),
                refresh_error: None,
            },
            1_600,
        );
        let change = machine
            .apply_input(
                MachineInput {
                    remark: Some("renamed".to_owned()),
                    sudo_password: Some("new-sudo".into()),
                    ..MachineInput::default()
                },
                2_000,
            )
            .expect("metadata update");
        assert!(!change.changed);
        assert_eq!(machine.status, MachineStatus::Online);
        assert_eq!(machine.last_checked_at, Some(1_500));
        assert_eq!(machine.latency_ms, Some(12));
    }

    #[test]
    fn invalid_updates_are_transactional_and_status_errors_are_bounded() {
        let mut machine = machine();
        machine.apply_status_report(
            MachineStatusReport {
                status: MachineStatus::Offline,
                checked_at: Some(1_500),
                latency_ms: None,
                refresh_error: Some("x".repeat(400)),
            },
            1_600,
        );
        assert_eq!(machine.refresh_error.chars().count(), 300);
        assert_eq!(machine.status, MachineStatus::Offline);
        let before = machine.clone();

        let error = machine
            .apply_input(
                MachineInput {
                    host: Some("new.example".to_owned()),
                    proxy_jump: Some("-oProxyCommand=bad".to_owned()),
                    ..MachineInput::default()
                },
                2_000,
            )
            .expect_err("invalid jump");
        assert_eq!(error.code, crate::ErrorCode::InvalidArgument);
        assert_eq!(machine, before);

        let error = machine
            .apply_input(
                MachineInput {
                    host: Some("new.example".to_owned()),
                    auth_value: Some("x".repeat(MAX_PASSWORD_CHARS + 1).into()),
                    ..MachineInput::default()
                },
                2_000,
            )
            .expect_err("password too long");
        assert_eq!(error.message, "登录密码过长");
        assert_eq!(machine, before);
    }

    #[test]
    fn protocol_metadata_aliases_and_legacy_serde_defaults_are_supported() {
        assert_eq!(MachineProtocol::default(), MachineProtocol::Ssh);
        for alias in ["", "ssh", " SSH ", "sftp"] {
            assert_eq!(
                MachineProtocol::parse(Some(alias)).expect("ssh alias"),
                MachineProtocol::Ssh
            );
        }
        assert_eq!(
            MachineProtocol::parse(Some("ftp")).expect("ftp"),
            MachineProtocol::Ftp
        );
        assert_eq!(
            MachineProtocol::parse(Some("FtPs")).expect("ftps"),
            MachineProtocol::Ftps
        );
        assert_eq!(
            MachineProtocol::parse(Some("telnet")).expect("telnet"),
            MachineProtocol::Telnet
        );
        assert_eq!(
            serde_json::from_str::<MachineProtocol>("\"sftp\"").expect("serde alias"),
            MachineProtocol::Ssh
        );
        assert_eq!(
            serde_json::to_string(&MachineProtocol::Telnet).expect("serde canonical"),
            "\"telnet\""
        );
        for invalid in ["rdp", "ftp ssh", "ftp\n"] {
            assert!(
                MachineProtocol::parse(Some(invalid)).is_err(),
                "{invalid:?}"
            );
        }
        assert!(serde_json::from_str::<MachineProtocol>("\"ftp\\n\"").is_err());
        assert!(serde_json::from_str::<MachineProtocol>("\"rdp\"").is_err());

        assert_eq!(MachineProtocol::Ssh.default_port(), 22);
        assert_eq!(MachineProtocol::Ftp.default_port(), 21);
        assert_eq!(MachineProtocol::Ftps.default_port(), 21);
        assert_eq!(MachineProtocol::Telnet.default_port(), 23);
        assert_eq!(MachineProtocol::Ssh.as_str(), "ssh");
        assert_eq!(MachineProtocol::Ftp.label(), "FTP");
        assert!(MachineProtocol::Ssh.supports_terminal());
        assert!(MachineProtocol::Telnet.supports_terminal());
        assert!(!MachineProtocol::Ftp.supports_terminal());
        assert!(MachineProtocol::Ftp.supports_files());
        assert!(MachineProtocol::Ftps.supports_files());
        assert!(!MachineProtocol::Telnet.supports_files());

        let mut legacy = serde_json::to_value(machine()).expect("machine json");
        legacy
            .as_object_mut()
            .expect("machine object")
            .remove("protocol");
        let decoded: Machine = serde_json::from_value(legacy).expect("legacy machine");
        assert_eq!(decoded.protocol, MachineProtocol::Ssh);

        let mut public_legacy = serde_json::to_value(machine().public_view()).expect("public json");
        public_legacy
            .as_object_mut()
            .expect("public object")
            .remove("protocol");
        let decoded_public: PublicMachine =
            serde_json::from_value(public_legacy).expect("legacy public machine");
        assert_eq!(decoded_public.protocol, MachineProtocol::Ssh);
    }

    #[test]
    fn protocol_defaults_ports_and_switches_clear_ssh_state() {
        for (protocol, expected_port) in [("ftp", 21), ("ftps", 21), ("telnet", 23)] {
            let created = Machine::create(
                MachineId::parse(format!("{protocol}-node")).expect("id"),
                MachineInput {
                    host: Some("protocol.example".to_owned()),
                    protocol: Some(protocol.to_owned()),
                    ..MachineInput::default()
                },
                1,
            )
            .expect("create protocol node");
            assert_eq!(created.port, expected_port);
            assert_eq!(created.protocol.as_str(), protocol);
        }

        let mut machine = Machine::create(
            MachineId::parse("key-node").expect("id"),
            MachineInput {
                host: Some("key.example".to_owned()),
                protocol: Some("ssh".to_owned()),
                auth_method: Some("key".to_owned()),
                auth_value: Some("INLINE PRIVATE KEY".into()),
                key_path: Some("/tmp/id_ed25519".to_owned()),
                key_pass: Some("key-passphrase".into()),
                ..MachineInput::default()
            },
            10,
        )
        .expect("key machine");
        machine.host_key = HostKeyState {
            fingerprint: "SHA256:trusted".to_owned(),
            algorithm: "ssh-ed25519".to_owned(),
            verified_at: 50,
        };
        machine.apply_status_report(
            MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(60),
                latency_ms: Some(12),
                refresh_error: None,
            },
            60,
        );

        let change = machine
            .apply_input(
                MachineInput {
                    protocol: Some("ftp".to_owned()),
                    ..MachineInput::default()
                },
                70,
            )
            .expect("switch to ftp");
        assert!(change.changed);
        assert!(change.target_changed);
        assert!(change.identity_changed);
        assert!(change.credentials_changed);
        assert_eq!(machine.protocol, MachineProtocol::Ftp);
        assert_eq!(machine.auth_method, AuthMethod::Password);
        assert!(machine.credentials.auth_value.is_empty());
        assert!(machine.credentials.key_path.is_empty());
        assert!(machine.credentials.key_pass.is_empty());
        assert!(machine.host_key.fingerprint.is_empty());
        assert_eq!(machine.host_key.verified_at, 0);
        assert_eq!(machine.status, MachineStatus::Unchecked);
        assert_eq!(machine.last_checked_at, None);
        assert_eq!(machine.latency_ms, None);
        assert_eq!(machine.refresh_error, "");

        let mut password_ssh = Machine::create(
            MachineId::parse("password-node").expect("id"),
            MachineInput {
                host: Some("password.example".to_owned()),
                auth_value: Some("reusable-password".into()),
                ..MachineInput::default()
            },
            1,
        )
        .expect("password machine");
        password_ssh.host_key = HostKeyState {
            fingerprint: "SHA256:trusted".to_owned(),
            algorithm: "ssh-ed25519".to_owned(),
            verified_at: 20,
        };
        password_ssh.apply_status_report(
            MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(20),
                latency_ms: Some(4),
                refresh_error: None,
            },
            20,
        );
        let change = password_ssh
            .apply_input(
                MachineInput {
                    protocol: Some("ftps".to_owned()),
                    ..MachineInput::default()
                },
                30,
            )
            .expect("switch to ftps");
        assert!(change.target_changed);
        assert_eq!(password_ssh.protocol, MachineProtocol::Ftps);
        assert_eq!(password_ssh.auth_method, AuthMethod::Password);
        assert_eq!(
            password_ssh.credentials.auth_value.expose(),
            "reusable-password"
        );
        assert!(password_ssh.host_key.fingerprint.is_empty());
        assert_eq!(password_ssh.status, MachineStatus::Unchecked);
    }

    #[test]
    fn non_ssh_protocols_reject_ssh_auth_but_allow_telnet_without_credentials() {
        for protocol in ["ftp", "ftps", "telnet"] {
            for auth_method in ["key", "agent", "keyboard_interactive"] {
                let error = Machine::create(
                    MachineId::parse(format!("{protocol}-{auth_method}")).expect("id"),
                    MachineInput {
                        host: Some("protocol.example".to_owned()),
                        protocol: Some(protocol.to_owned()),
                        auth_method: Some(auth_method.to_owned()),
                        ..MachineInput::default()
                    },
                    1,
                )
                .expect_err("non-ssh ssh auth must be rejected");
                assert_eq!(error.code, crate::ErrorCode::InvalidArgument);
            }
        }

        let ftp = Machine::create(
            MachineId::parse("ftp-draft").expect("id"),
            MachineInput {
                host: Some("ftp.example".to_owned()),
                protocol: Some("ftp".to_owned()),
                user: Some("alice".to_owned()),
                ..MachineInput::default()
            },
            1,
        )
        .expect("ftp draft");
        assert_eq!(ftp.auth_method, AuthMethod::Password);
        assert_eq!(
            ftp.validate_for_connection()
                .expect_err("ftp password required")
                .message,
            "缺少登录密码"
        );

        let mut ftp = ftp;
        ftp.apply_input(
            MachineInput {
                auth_value: Some("ftp-password".into()),
                ..MachineInput::default()
            },
            2,
        )
        .expect("set ftp password");
        ftp.validate_for_connection().expect("ftp password");

        let mut ftp = ftp;
        let before = ftp.clone();
        let error = ftp
            .apply_input(
                MachineInput {
                    auth_method: Some("agent".to_owned()),
                    ..MachineInput::default()
                },
                3,
            )
            .expect_err("ftp agent auth must be rejected");
        assert_eq!(error.code, crate::ErrorCode::InvalidArgument);
        assert_eq!(ftp, before);

        let mut telnet = Machine::create(
            MachineId::parse("telnet-node").expect("id"),
            MachineInput {
                host: Some("telnet.example".to_owned()),
                protocol: Some("telnet".to_owned()),
                ..MachineInput::default()
            },
            1,
        )
        .expect("telnet");
        assert!(telnet.credentials.auth_value.is_empty());
        telnet
            .validate_for_connection()
            .expect("telnet needs no credentials");
        let error = telnet
            .apply_input(
                MachineInput {
                    auth_method: Some("key".to_owned()),
                    ..MachineInput::default()
                },
                2,
            )
            .expect_err("telnet key auth must be rejected");
        assert_eq!(error.code, crate::ErrorCode::InvalidArgument);
    }

    #[test]
    fn outbound_proxy_identity_agent_and_agent_forwarding_validate_and_update() {
        let mut machine = Machine::create(
            MachineId::parse("proxy-node").expect("id"),
            MachineInput {
                host: Some("target.example".to_owned()),
                user: Some("ops".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("login-secret")),
                outbound_proxy_mode: Some("socks5".to_owned()),
                outbound_proxy_host: Some("127.0.0.1".to_owned()),
                outbound_proxy_port: Some(9050),
                outbound_proxy_username: Some("alice".to_owned()),
                outbound_proxy_password: Some(SecretString::from("proxy-secret")),
                identity_agent: Some("~/.ssh/agent.sock".to_owned()),
                forward_agent: Some(true),
                ..MachineInput::default()
            },
            1,
        )
        .expect("create proxied machine");
        assert_eq!(machine.outbound_proxy_mode, SshOutboundProxyMode::Socks5);
        assert_eq!(machine.outbound_proxy_host, "127.0.0.1");
        assert_eq!(machine.outbound_proxy_port, 9050);
        assert_eq!(machine.outbound_proxy_username, "alice");
        assert_eq!(machine.identity_agent, "~/.ssh/agent.sock");
        assert!(machine.forward_agent);
        assert_eq!(machine.credentials.proxy_password.expose(), "proxy-secret");
        let public = machine.public_view();
        assert!(public.has_proxy_password);
        assert_eq!(public.outbound_proxy_mode, SshOutboundProxyMode::Socks5);
        assert!(!format!("{public:?}").contains("proxy-secret"));

        machine
            .apply_input(
                MachineInput {
                    outbound_proxy_port: Some(1081),
                    ..MachineInput::default()
                },
                2,
            )
            .expect("update proxy port");
        assert_eq!(machine.outbound_proxy_port, 1081);
        assert_eq!(machine.credentials.proxy_password.expose(), "proxy-secret");

        machine
            .apply_input(
                MachineInput {
                    outbound_proxy_username: Some(String::new()),
                    outbound_proxy_password: Some(SecretString::default()),
                    ..MachineInput::default()
                },
                3,
            )
            .expect("clear proxy auth");
        assert!(machine.outbound_proxy_username.is_empty());
        assert!(machine.credentials.proxy_password.is_empty());

        let before = machine.clone();
        let error = machine
            .apply_input(
                MachineInput {
                    proxy_jump: Some("ops@jump.example:22".to_owned()),
                    ..MachineInput::default()
                },
                4,
            )
            .expect_err("proxy and ProxyJump conflict");
        assert_eq!(error.code, crate::ErrorCode::InvalidArgument);
        assert_eq!(machine, before);

        let command = Machine::create(
            MachineId::parse("command-node").expect("id"),
            MachineInput {
                host: Some("command.example".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("login-secret")),
                outbound_proxy_mode: Some("command".to_owned()),
                outbound_proxy_command: Some("ssh -W %h:%p bastion".to_owned()),
                ..MachineInput::default()
            },
            1,
        )
        .expect("command proxy");
        assert_eq!(command.outbound_proxy_mode, SshOutboundProxyMode::Command);
        assert!(
            Machine::create(
                MachineId::parse("invalid-command").expect("id"),
                MachineInput {
                    host: Some("command.example".to_owned()),
                    auth_value: Some(SecretString::from("login-secret")),
                    outbound_proxy_mode: Some("command".to_owned()),
                    outbound_proxy_command: Some("ssh\nbad".to_owned()),
                    ..MachineInput::default()
                },
                1,
            )
            .is_err()
        );
    }
}

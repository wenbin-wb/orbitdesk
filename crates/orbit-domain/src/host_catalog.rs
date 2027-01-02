use serde::{Deserialize, Serialize};

use crate::error::OrbitError;
use crate::machine::{
    AuthMethod, Machine, MachineInput, MachineProtocol, PublicMachine, SshOutboundProxyMode,
    normalize_server_alive_count_max, normalize_server_alive_interval, normalize_tags,
};
use crate::network::{ProxyJump, normalize_host, normalize_port, normalize_user};

const CATALOG_VERSION: u32 = 1;
const MAX_CATALOG_BYTES: usize = 8 * 1024 * 1024;
const MAX_CATALOG_ENTRIES: usize = 10_000;
const MAX_ENTRY_NAME_CHARS: usize = 128;
const MAX_TEXT_CHARS: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostCatalogExportFormat {
    Json,
    Csv,
    OpenSsh,
}

impl HostCatalogExportFormat {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
            Self::OpenSsh => "openssh",
        }
    }

    pub fn parse(value: &str) -> Result<Self, OrbitError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "json" => Ok(Self::Json),
            "csv" => Ok(Self::Csv),
            "openssh" | "ssh" | "ssh-config" => Ok(Self::OpenSsh),
            _ => Err(OrbitError::invalid_argument("不支持的主机目录导出格式")),
        }
    }
}

/// A secret-free representation of a saved host.
///
/// Passwords, private-key contents, key passphrases, and sudo passwords are
/// intentionally absent, so this type is safe to serialize for imports,
/// exports, and backup transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostCatalogEntry {
    pub name: String,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub protocol: MachineProtocol,
    #[serde(default)]
    pub user: String,
    pub auth_method: AuthMethod,
    #[serde(default)]
    pub key_path: String,
    #[serde(default)]
    pub proxy_jump: String,
    #[serde(default)]
    pub group_id: String,
    #[serde(default)]
    pub remark: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub is_top: bool,
    #[serde(default)]
    pub position: i64,
    #[serde(default)]
    pub login_shell: String,
    #[serde(default)]
    pub server_alive_interval: Option<u32>,
    #[serde(default)]
    pub server_alive_count_max: Option<u32>,
    #[serde(default)]
    pub identities_only: Option<bool>,
    #[serde(default)]
    pub identity_agent: String,
    #[serde(default)]
    pub forward_agent: Option<bool>,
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
}

impl HostCatalogEntry {
    pub fn from_machine(machine: &Machine) -> Self {
        Self {
            name: machine.name.clone(),
            host: machine.host.clone(),
            port: machine.port,
            protocol: machine.protocol,
            user: machine.user.clone(),
            auth_method: machine.auth_method,
            key_path: machine.credentials.key_path.clone(),
            proxy_jump: machine.proxy_jump.as_str().to_owned(),
            group_id: machine.group_id.clone(),
            remark: machine.remark.clone(),
            tags: machine.tags.clone(),
            is_top: machine.is_top,
            position: machine.position,
            login_shell: machine.login_shell.clone(),
            server_alive_interval: Some(machine.server_alive_interval),
            server_alive_count_max: Some(machine.server_alive_count_max),
            identities_only: Some(machine.identities_only),
            identity_agent: machine.identity_agent.clone(),
            forward_agent: Some(machine.forward_agent),
            outbound_proxy_mode: machine.outbound_proxy_mode,
            outbound_proxy_host: machine.outbound_proxy_host.clone(),
            outbound_proxy_port: machine.outbound_proxy_port,
            outbound_proxy_username: machine.outbound_proxy_username.clone(),
            outbound_proxy_command: machine.outbound_proxy_command.clone(),
        }
    }

    pub fn from_public(machine: &PublicMachine) -> Self {
        Self {
            name: machine.name.clone(),
            host: machine.host.clone(),
            port: machine.port,
            protocol: machine.protocol,
            user: machine.user.clone(),
            auth_method: machine.auth_method,
            key_path: String::new(),
            proxy_jump: machine.proxy_jump.as_str().to_owned(),
            group_id: machine.group_id.clone(),
            remark: machine.remark.clone(),
            tags: machine.tags.clone(),
            is_top: machine.is_top,
            position: machine.position,
            login_shell: machine.login_shell.clone(),
            server_alive_interval: Some(machine.server_alive_interval),
            server_alive_count_max: Some(machine.server_alive_count_max),
            identities_only: Some(machine.identities_only),
            identity_agent: machine.identity_agent.clone(),
            forward_agent: Some(machine.forward_agent),
            outbound_proxy_mode: machine.outbound_proxy_mode,
            outbound_proxy_host: machine.outbound_proxy_host.clone(),
            outbound_proxy_port: machine.outbound_proxy_port,
            outbound_proxy_username: machine.outbound_proxy_username.clone(),
            outbound_proxy_command: machine.outbound_proxy_command.clone(),
        }
    }

    pub fn validate(&self) -> Result<(), OrbitError> {
        if self.name.trim().is_empty()
            || self.name.chars().count() > MAX_ENTRY_NAME_CHARS
            || self.name.chars().any(char::is_control)
        {
            return Err(OrbitError::invalid_argument("主机名称格式无效"));
        }
        normalize_host(&self.host)?;
        normalize_port(u32::from(self.port))?;
        if self.protocol != MachineProtocol::Ssh && self.auth_method != AuthMethod::Password {
            return Err(OrbitError::invalid_argument("该主机协议仅支持密码认证"));
        }
        if !self.user.is_empty() {
            normalize_user(&self.user)?;
        }
        validate_optional_text("私钥路径", &self.key_path, false)?;
        ProxyJump::parse(&self.proxy_jump)?;
        validate_optional_text("分组", &self.group_id, false)?;
        validate_optional_text("备注", &self.remark, true)?;
        validate_optional_text("登录 Shell", &self.login_shell, false)?;
        normalize_tags(&self.tags)?;
        if let Some(interval) = self.server_alive_interval {
            normalize_server_alive_interval(interval)?;
        }
        if let Some(count) = self.server_alive_count_max {
            normalize_server_alive_count_max(count)?;
        }
        validate_optional_text("IdentityAgent 路径", &self.identity_agent, false)?;
        if self.protocol != MachineProtocol::Ssh
            && (self.outbound_proxy_mode != SshOutboundProxyMode::Direct
                || !self.identity_agent.trim().is_empty()
                || self.forward_agent == Some(true))
        {
            return Err(OrbitError::invalid_argument(
                "非 SSH 主机不能配置出站代理、IdentityAgent 或 Agent 转发",
            ));
        }
        match self.outbound_proxy_mode {
            SshOutboundProxyMode::Direct => {}
            SshOutboundProxyMode::Socks5 | SshOutboundProxyMode::HttpConnect => {
                normalize_host(&self.outbound_proxy_host)?;
                if self.outbound_proxy_port != 0 {
                    normalize_port(u32::from(self.outbound_proxy_port))?;
                }
                validate_optional_text("出站代理用户名", &self.outbound_proxy_username, false)?;
            }
            SshOutboundProxyMode::Command => {
                validate_optional_text("ProxyCommand", &self.outbound_proxy_command, false)?;
                if self.outbound_proxy_command.trim().is_empty() {
                    return Err(OrbitError::invalid_argument("ProxyCommand 不能为空"));
                }
                if !self.proxy_jump.is_empty() {
                    return Err(OrbitError::invalid_argument(
                        "ProxyCommand 与 ProxyJump 不能同时配置",
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn to_machine_input(&self) -> Result<MachineInput, OrbitError> {
        self.validate()?;
        Ok(MachineInput {
            name: Some(self.name.clone()),
            host: Some(self.host.clone()),
            port: Some(u32::from(self.port)),
            protocol: Some(self.protocol.as_str().to_owned()),
            user: (!self.user.trim().is_empty()).then(|| self.user.clone()),
            auth_method: Some(self.auth_method.as_str().to_owned()),
            key_path: (self.protocol == MachineProtocol::Ssh && !self.key_path.trim().is_empty())
                .then(|| self.key_path.clone()),
            proxy_jump: Some(self.proxy_jump.clone()),
            group_id: Some(self.group_id.clone()),
            remark: Some(self.remark.clone()),
            tags: Some(self.tags.clone()),
            is_top: Some(self.is_top),
            position: Some(self.position),
            server_alive_interval: self.server_alive_interval,
            server_alive_count_max: self.server_alive_count_max,
            identities_only: self.identities_only,
            identity_agent: Some(self.identity_agent.clone()),
            forward_agent: self.forward_agent,
            outbound_proxy_mode: Some(self.outbound_proxy_mode.as_str().to_owned()),
            outbound_proxy_host: Some(self.outbound_proxy_host.clone()),
            outbound_proxy_port: Some(u32::from(self.outbound_proxy_port)),
            outbound_proxy_username: Some(self.outbound_proxy_username.clone()),
            outbound_proxy_command: Some(self.outbound_proxy_command.clone()),
            login_shell: Some(self.login_shell.clone()),
            ..MachineInput::default()
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostCatalogDocument {
    pub version: u32,
    pub hosts: Vec<HostCatalogEntry>,
}

impl HostCatalogDocument {
    pub fn from_machines(machines: &[Machine]) -> Self {
        Self {
            version: CATALOG_VERSION,
            hosts: machines
                .iter()
                .map(HostCatalogEntry::from_machine)
                .collect(),
        }
    }

    pub fn from_public_machines(machines: &[PublicMachine]) -> Self {
        Self {
            version: CATALOG_VERSION,
            hosts: machines.iter().map(HostCatalogEntry::from_public).collect(),
        }
    }

    pub fn validate(&self) -> Result<(), OrbitError> {
        if self.version != CATALOG_VERSION {
            return Err(OrbitError::invalid_argument(format!(
                "不支持的主机目录版本：{}",
                self.version
            )));
        }
        validate_catalog(&self.hosts)
    }

    pub fn to_json(&self) -> Result<String, OrbitError> {
        self.validate()?;
        serde_json::to_string_pretty(self)
            .map_err(|error| OrbitError::invalid_argument(format!("无法导出主机目录：{error}")))
    }

    pub fn from_json(input: &str) -> Result<Self, OrbitError> {
        if input.len() > MAX_CATALOG_BYTES {
            return Err(OrbitError::invalid_argument("主机目录文件过大"));
        }
        let document = serde_json::from_str::<Self>(input).map_err(|error| {
            OrbitError::invalid_argument(format!("主机目录 JSON 无效：{error}"))
        })?;
        document.validate()?;
        Ok(document)
    }

    pub fn to_csv(&self) -> Result<String, OrbitError> {
        self.validate()?;
        Ok(serialize_catalog_csv(&self.hosts))
    }

    pub fn from_csv(input: &str) -> Result<Self, OrbitError> {
        if input.len() > MAX_CATALOG_BYTES {
            return Err(OrbitError::invalid_argument("主机目录文件过大"));
        }
        let hosts = parse_catalog_csv(input)?;
        validate_catalog(&hosts)?;
        Ok(Self {
            version: CATALOG_VERSION,
            hosts,
        })
    }
}

pub fn export_catalog_json(machines: &[Machine]) -> Result<String, OrbitError> {
    HostCatalogDocument::from_machines(machines).to_json()
}

pub fn import_catalog_json(input: &str) -> Result<Vec<HostCatalogEntry>, OrbitError> {
    HostCatalogDocument::from_json(input).map(|document| document.hosts)
}

pub fn export_catalog_csv(machines: &[Machine]) -> Result<String, OrbitError> {
    HostCatalogDocument::from_machines(machines).to_csv()
}

pub fn import_catalog_csv(input: &str) -> Result<Vec<HostCatalogEntry>, OrbitError> {
    HostCatalogDocument::from_csv(input).map(|document| document.hosts)
}

pub fn export_catalog(
    machines: &[Machine],
    format: HostCatalogExportFormat,
) -> Result<String, OrbitError> {
    let document = HostCatalogDocument::from_machines(machines);
    match format {
        HostCatalogExportFormat::Json => document.to_json(),
        HostCatalogExportFormat::Csv => document.to_csv(),
        HostCatalogExportFormat::OpenSsh => export_openssh_config(&document.hosts),
    }
}

pub fn import_catalog(
    format: HostCatalogExportFormat,
    input: &str,
) -> Result<Vec<HostCatalogEntry>, OrbitError> {
    match format {
        HostCatalogExportFormat::Json => import_catalog_json(input),
        HostCatalogExportFormat::Csv => import_catalog_csv(input),
        HostCatalogExportFormat::OpenSsh => import_openssh_config(input),
    }
}

fn validate_catalog(hosts: &[HostCatalogEntry]) -> Result<(), OrbitError> {
    if hosts.len() > MAX_CATALOG_ENTRIES {
        return Err(OrbitError::invalid_argument(format!(
            "主机目录最多支持 {MAX_CATALOG_ENTRIES} 条记录"
        )));
    }
    for entry in hosts {
        entry.validate()?;
    }
    Ok(())
}

fn validate_optional_text(
    label: &str,
    value: &str,
    allow_newlines: bool,
) -> Result<(), OrbitError> {
    if value.chars().count() > MAX_TEXT_CHARS
        || value.chars().any(|character| {
            character.is_control() && !(allow_newlines && matches!(character, '\n' | '\t'))
        })
    {
        return Err(OrbitError::invalid_argument(format!("{label}格式无效")));
    }
    Ok(())
}

const CSV_HEADER: [&str; 24] = [
    "name",
    "host",
    "port",
    "protocol",
    "user",
    "auth_method",
    "key_path",
    "proxy_jump",
    "group_id",
    "remark",
    "tags",
    "is_top",
    "position",
    "login_shell",
    "server_alive_interval",
    "server_alive_count_max",
    "identities_only",
    "identity_agent",
    "forward_agent",
    "outbound_proxy_mode",
    "outbound_proxy_host",
    "outbound_proxy_port",
    "outbound_proxy_username",
    "outbound_proxy_command",
];

fn serialize_catalog_csv(hosts: &[HostCatalogEntry]) -> String {
    let mut output = CSV_HEADER.join(",");
    output.push_str("\r\n");
    for entry in hosts {
        let fields = [
            entry.name.clone(),
            entry.host.clone(),
            entry.port.to_string(),
            entry.protocol.as_str().to_owned(),
            entry.user.clone(),
            entry.auth_method.as_str().to_owned(),
            entry.key_path.clone(),
            entry.proxy_jump.clone(),
            entry.group_id.clone(),
            entry.remark.clone(),
            entry.tags.join(";"),
            entry.is_top.to_string(),
            entry.position.to_string(),
            entry.login_shell.clone(),
            entry
                .server_alive_interval
                .map(|value| value.to_string())
                .unwrap_or_default(),
            entry
                .server_alive_count_max
                .map(|value| value.to_string())
                .unwrap_or_default(),
            entry
                .identities_only
                .map(|value| value.to_string())
                .unwrap_or_default(),
            entry.identity_agent.clone(),
            entry
                .forward_agent
                .map(|value| value.to_string())
                .unwrap_or_default(),
            entry.outbound_proxy_mode.as_str().to_owned(),
            entry.outbound_proxy_host.clone(),
            entry.outbound_proxy_port.to_string(),
            entry.outbound_proxy_username.clone(),
            entry.outbound_proxy_command.clone(),
        ];
        output.push_str(
            &fields
                .into_iter()
                .map(|field| csv_quote(&field))
                .collect::<Vec<_>>()
                .join(","),
        );
        output.push_str("\r\n");
    }
    output
}

fn csv_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn parse_catalog_csv(input: &str) -> Result<Vec<HostCatalogEntry>, OrbitError> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let rows = parse_csv_rows(input)?;
    let Some(header) = rows.first() else {
        return Err(OrbitError::invalid_argument("CSV 缺少表头"));
    };
    let header = header
        .iter()
        .map(|value| value.trim().to_ascii_lowercase())
        .collect::<Vec<_>>();
    let index = |name: &str| header.iter().position(|value| value == name);
    for required in ["name", "host", "port"] {
        if index(required).is_none() {
            return Err(OrbitError::invalid_argument(format!(
                "CSV 缺少必需列：{required}"
            )));
        }
    }
    let field = |row: &[String], name: &str| -> Result<String, OrbitError> {
        let Some(position) = index(name) else {
            return Ok(String::new());
        };
        row.get(position)
            .cloned()
            .ok_or_else(|| OrbitError::invalid_argument(format!("CSV 行缺少列：{name}")))
    };

    let mut hosts = Vec::new();
    for (row_index, row) in rows.iter().enumerate().skip(1) {
        if row.iter().all(|value| value.trim().is_empty()) {
            continue;
        }
        let port_text = field(row, "port")?;
        let port = port_text.trim().parse::<u32>().map_err(|_| {
            OrbitError::invalid_argument(format!("CSV 第 {} 行端口无效", row_index + 1))
        })?;
        let port = normalize_port(port)?;
        let protocol = MachineProtocol::parse(Some(&field(row, "protocol")?))?;
        let auth_method = AuthMethod::parse(Some(&field(row, "auth_method")?))?;
        let tags = normalize_tags(field(row, "tags")?.split(';'))?;
        let is_top = parse_optional_bool(&field(row, "is_top")?, false)?;
        let position = field(row, "position")?.trim().parse::<i64>().unwrap_or(0);
        let server_alive_interval = parse_optional_u32(&field(row, "server_alive_interval")?)?;
        let server_alive_count_max = parse_optional_u32(&field(row, "server_alive_count_max")?)?;
        let identities_only_text = field(row, "identities_only")?;
        let identities_only = if identities_only_text.trim().is_empty() {
            None
        } else {
            Some(parse_bool_text(&identities_only_text)?)
        };
        let forward_agent_text = field(row, "forward_agent")?;
        let forward_agent = if forward_agent_text.trim().is_empty() {
            None
        } else {
            Some(parse_bool_text(&forward_agent_text)?)
        };
        let outbound_proxy_port_text = field(row, "outbound_proxy_port")?;
        let outbound_proxy_port = if outbound_proxy_port_text.trim().is_empty() {
            0
        } else {
            outbound_proxy_port_text
                .trim()
                .parse::<u16>()
                .map_err(|_| OrbitError::invalid_argument("出站代理端口无效"))?
        };
        let entry = HostCatalogEntry {
            name: field(row, "name")?,
            host: field(row, "host")?,
            port,
            protocol,
            user: field(row, "user")?,
            auth_method,
            key_path: field(row, "key_path")?,
            proxy_jump: field(row, "proxy_jump")?,
            group_id: field(row, "group_id")?,
            remark: field(row, "remark")?,
            tags,
            is_top,
            position,
            login_shell: field(row, "login_shell")?,
            server_alive_interval,
            server_alive_count_max,
            identities_only,
            identity_agent: field(row, "identity_agent")?,
            forward_agent,
            outbound_proxy_mode: SshOutboundProxyMode::parse(Some(&field(
                row,
                "outbound_proxy_mode",
            )?))?,
            outbound_proxy_host: field(row, "outbound_proxy_host")?,
            outbound_proxy_port,
            outbound_proxy_username: field(row, "outbound_proxy_username")?,
            outbound_proxy_command: field(row, "outbound_proxy_command")?,
        };
        entry.validate()?;
        hosts.push(entry);
    }
    Ok(hosts)
}

fn parse_csv_rows(input: &str) -> Result<Vec<Vec<String>>, OrbitError> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut characters = input.chars().peekable();
    let mut in_quotes = false;
    let mut field_started = false;
    while let Some(character) = characters.next() {
        if in_quotes {
            if character == '"' {
                if characters.peek() == Some(&'"') {
                    characters.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(character);
            }
            continue;
        }
        match character {
            '"' if !field_started => {
                in_quotes = true;
                field_started = true;
            }
            ',' => {
                row.push(std::mem::take(&mut field));
                field_started = false;
            }
            '\r' => {
                if characters.peek() == Some(&'\n') {
                    characters.next();
                }
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                field_started = false;
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                field_started = false;
            }
            _ => {
                field.push(character);
                field_started = true;
            }
        }
    }
    if in_quotes {
        return Err(OrbitError::invalid_argument("CSV 引号未闭合"));
    }
    if field_started || !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    while rows
        .last()
        .is_some_and(|row| row.iter().all(String::is_empty))
    {
        rows.pop();
    }
    Ok(rows)
}

fn parse_optional_u32(value: &str) -> Result<Option<u32>, OrbitError> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    value
        .parse::<u32>()
        .map(Some)
        .map_err(|_| OrbitError::invalid_argument("数值格式无效"))
}

fn parse_optional_bool(value: &str, default: bool) -> Result<bool, OrbitError> {
    let value = value.trim();
    if value.is_empty() {
        Ok(default)
    } else {
        parse_bool_text(value)
    }
}

fn parse_bool_text(value: &str) -> Result<bool, OrbitError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "1" | "on" => Ok(true),
        "false" | "no" | "0" | "off" => Ok(false),
        _ => Err(OrbitError::invalid_argument("布尔值格式无效")),
    }
}

#[derive(Debug, Clone, Default)]
struct OpenSshOptions {
    hostname: Option<String>,
    port: Option<u16>,
    user: Option<String>,
    identity_file: Option<String>,
    identity_agent: Option<String>,
    preferred_authentications: Option<Vec<String>>,
    proxy_jump: Option<String>,
    proxy_command: Option<String>,
    forward_agent: Option<bool>,
    server_alive_interval: Option<u32>,
    server_alive_count_max: Option<u32>,
    identities_only: Option<bool>,
}

pub fn import_openssh_config(input: &str) -> Result<Vec<HostCatalogEntry>, OrbitError> {
    if input.len() > MAX_CATALOG_BYTES {
        return Err(OrbitError::invalid_argument("SSH 配置文件过大"));
    }
    let mut defaults = OpenSshOptions::default();
    let mut aliases: Vec<String> = Vec::new();
    let mut current: Option<OpenSshOptions> = None;
    let mut blocks: Vec<(String, OpenSshOptions)> = Vec::new();
    let mut ignore_until_host = false;

    for (line_index, raw_line) in input.lines().enumerate() {
        let line_number = line_index + 1;
        let tokens = tokenize_openssh_line(raw_line);
        if tokens.is_empty() {
            continue;
        }
        let (keyword, args) = split_openssh_directive(&tokens);
        if ignore_until_host && !keyword.eq_ignore_ascii_case("host") {
            continue;
        }
        match keyword.to_ascii_lowercase().as_str() {
            "host" => {
                flush_openssh_block(&mut blocks, &mut aliases, &mut current);
                ignore_until_host = false;
                aliases = args;
                current = Some(defaults.clone());
            }
            "match" => {
                flush_openssh_block(&mut blocks, &mut aliases, &mut current);
                current = None;
                ignore_until_host = true;
            }
            _ => {
                let Some(target) = current.as_mut() else {
                    apply_openssh_option(&mut defaults, &keyword, &args, line_number)?;
                    continue;
                };
                apply_openssh_option(target, &keyword, &args, line_number)?;
            }
        }
    }
    flush_openssh_block(&mut blocks, &mut aliases, &mut current);

    let mut merged: Vec<(String, OpenSshOptions)> = Vec::new();
    for (alias, options) in blocks {
        if let Some((_, existing)) = merged.iter_mut().find(|(name, _)| name == &alias) {
            merge_openssh_options(existing, options);
        } else {
            merged.push((alias, options));
        }
    }
    let mut fallback = OpenSshOptions::default();
    let mut concrete = Vec::new();
    for (alias, options) in merged {
        if alias == "*" {
            merge_openssh_options(&mut fallback, options);
        } else {
            concrete.push((alias, options));
        }
    }

    let mut entries = Vec::new();
    for (index, (alias, mut options)) in concrete.into_iter().enumerate() {
        if alias.trim().is_empty()
            || alias.starts_with('-')
            || alias
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
        {
            continue;
        }
        merge_openssh_fallback(&mut options, fallback.clone());
        let host = normalize_host(options.hostname.as_deref().unwrap_or(&alias))?;
        let user = match options.user.as_deref() {
            Some(value) => normalize_user(value)?,
            None => String::new(),
        };
        let proxy_jump = ProxyJump::parse(options.proxy_jump.as_deref().unwrap_or(""))?;
        let entry = HostCatalogEntry {
            name: alias,
            host,
            port: options.port.unwrap_or(22),
            protocol: MachineProtocol::Ssh,
            user,
            auth_method: openssh_auth_method(&options),
            key_path: options.identity_file.unwrap_or_default(),
            proxy_jump: proxy_jump.to_string(),
            group_id: String::new(),
            remark: String::new(),
            tags: Vec::new(),
            is_top: false,
            position: i64::try_from(index).unwrap_or(i64::MAX),
            login_shell: String::new(),
            server_alive_interval: options.server_alive_interval,
            server_alive_count_max: options.server_alive_count_max,
            identities_only: options.identities_only,
            identity_agent: options.identity_agent.unwrap_or_default(),
            forward_agent: options.forward_agent,
            outbound_proxy_mode: if options.proxy_command.is_some() {
                SshOutboundProxyMode::Command
            } else {
                SshOutboundProxyMode::Direct
            },
            outbound_proxy_host: String::new(),
            outbound_proxy_port: 0,
            outbound_proxy_username: String::new(),
            outbound_proxy_command: options.proxy_command.unwrap_or_default(),
        };
        entry.validate()?;
        entries.push(entry);
    }
    validate_catalog(&entries)?;
    Ok(entries)
}

fn flush_openssh_block(
    blocks: &mut Vec<(String, OpenSshOptions)>,
    aliases: &mut Vec<String>,
    current: &mut Option<OpenSshOptions>,
) {
    let Some(options) = current.take() else {
        aliases.clear();
        return;
    };
    for alias in aliases.drain(..) {
        if alias == "*" {
            blocks.push((alias, options.clone()));
            continue;
        }
        if alias.contains('*') || alias.contains('?') || alias.starts_with('!') {
            continue;
        }
        blocks.push((alias, options.clone()));
    }
}

fn merge_openssh_options(existing: &mut OpenSshOptions, incoming: OpenSshOptions) {
    existing.hostname = existing.hostname.take().or(incoming.hostname);
    existing.port = existing.port.or(incoming.port);
    existing.user = existing.user.take().or(incoming.user);
    existing.identity_file = existing.identity_file.take().or(incoming.identity_file);
    existing.identity_agent = existing.identity_agent.take().or(incoming.identity_agent);
    existing.preferred_authentications = existing
        .preferred_authentications
        .take()
        .or(incoming.preferred_authentications);
    existing.proxy_jump = existing.proxy_jump.take().or(incoming.proxy_jump);
    existing.proxy_command = existing.proxy_command.take().or(incoming.proxy_command);
    existing.forward_agent = existing.forward_agent.or(incoming.forward_agent);
    existing.server_alive_interval = existing
        .server_alive_interval
        .or(incoming.server_alive_interval);
    existing.server_alive_count_max = existing
        .server_alive_count_max
        .or(incoming.server_alive_count_max);
    existing.identities_only = existing.identities_only.or(incoming.identities_only);
}

fn merge_openssh_fallback(options: &mut OpenSshOptions, fallback: OpenSshOptions) {
    options.hostname = options.hostname.take().or(fallback.hostname);
    options.port = options.port.or(fallback.port);
    options.user = options.user.take().or(fallback.user);
    options.identity_file = options.identity_file.take().or(fallback.identity_file);
    options.identity_agent = options.identity_agent.take().or(fallback.identity_agent);
    options.preferred_authentications = options
        .preferred_authentications
        .take()
        .or(fallback.preferred_authentications);
    options.proxy_jump = options.proxy_jump.take().or(fallback.proxy_jump);
    options.proxy_command = options.proxy_command.take().or(fallback.proxy_command);
    options.forward_agent = options.forward_agent.or(fallback.forward_agent);
    options.server_alive_interval = options
        .server_alive_interval
        .or(fallback.server_alive_interval);
    options.server_alive_count_max = options
        .server_alive_count_max
        .or(fallback.server_alive_count_max);
    options.identities_only = options.identities_only.or(fallback.identities_only);
}

fn apply_openssh_option(
    options: &mut OpenSshOptions,
    keyword: &str,
    args: &[String],
    line_number: usize,
) -> Result<(), OrbitError> {
    let one = |label: &str| -> Result<String, OrbitError> {
        if args.len() != 1 || args[0].trim().is_empty() {
            return Err(OrbitError::invalid_argument(format!(
                "第 {line_number} 行 {label} 需要一个参数"
            )));
        }
        Ok(args[0].clone())
    };
    match keyword.to_ascii_lowercase().as_str() {
        "hostname" if options.hostname.is_none() => {
            options.hostname = Some(normalize_host(&one("HostName")?)?);
        }
        "port" if options.port.is_none() => {
            let value = one("Port")?.parse::<u32>().map_err(|_| {
                OrbitError::invalid_argument(format!("第 {line_number} 行 Port 无效"))
            })?;
            options.port = Some(normalize_port(value)?);
        }
        "user" if options.user.is_none() => {
            options.user = Some(normalize_user(&one("User")?)?);
        }
        "identityfile" if options.identity_file.is_none() => {
            let path = one("IdentityFile")?;
            validate_optional_text("私钥路径", &path, false)?;
            options.identity_file = Some(path);
        }
        "identityagent" if options.identity_agent.is_none() => {
            let value = one("IdentityAgent")?;
            validate_optional_text("SSH Agent 套接字", &value, false)?;
            options.identity_agent = Some(value);
        }
        "preferredauthentications" if options.preferred_authentications.is_none() => {
            if args.is_empty() {
                return Err(OrbitError::invalid_argument(format!(
                    "第 {line_number} 行 PreferredAuthentications 需要一个参数"
                )));
            }
            let methods = args
                .iter()
                .flat_map(|value| value.split(','))
                .map(|value| value.trim().to_ascii_lowercase())
                .filter(|value| !value.is_empty())
                .collect::<Vec<_>>();
            if methods.is_empty()
                || methods.iter().any(|value| {
                    !value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                })
            {
                return Err(OrbitError::invalid_argument(format!(
                    "第 {line_number} 行 PreferredAuthentications 格式无效"
                )));
            }
            options.preferred_authentications = Some(methods);
        }
        "proxyjump" if options.proxy_jump.is_none() => {
            let value = one("ProxyJump")?;
            options.proxy_jump = Some(ProxyJump::parse(&value)?.to_string());
        }
        "proxycommand" if options.proxy_command.is_none() => {
            if args.is_empty() {
                return Err(OrbitError::invalid_argument(format!(
                    "第 {line_number} 行 ProxyCommand 需要命令"
                )));
            }
            let command = args.join(" ");
            validate_optional_text("ProxyCommand", &command, false)?;
            options.proxy_command = Some(command);
        }
        "forwardagent" if options.forward_agent.is_none() => {
            options.forward_agent = Some(parse_bool_text(&one("ForwardAgent")?)?);
        }
        "serveraliveinterval" if options.server_alive_interval.is_none() => {
            let value = one("ServerAliveInterval")?.parse::<u32>().map_err(|_| {
                OrbitError::invalid_argument(format!(
                    "第 {line_number} 行 ServerAliveInterval 无效"
                ))
            })?;
            options.server_alive_interval = Some(normalize_server_alive_interval(value)?);
        }
        "serveralivecountmax" if options.server_alive_count_max.is_none() => {
            let value = one("ServerAliveCountMax")?.parse::<u32>().map_err(|_| {
                OrbitError::invalid_argument(format!(
                    "第 {line_number} 行 ServerAliveCountMax 无效"
                ))
            })?;
            options.server_alive_count_max = Some(normalize_server_alive_count_max(value)?);
        }
        "identitiesonly" if options.identities_only.is_none() => {
            options.identities_only = Some(parse_bool_text(&one("IdentitiesOnly")?)?);
        }
        _ => {}
    }
    Ok(())
}

fn openssh_auth_method(options: &OpenSshOptions) -> AuthMethod {
    if options.identity_file.is_some() {
        return AuthMethod::Key;
    }
    let preferred = options
        .preferred_authentications
        .as_deref()
        .unwrap_or_default();
    if preferred.iter().any(|method| {
        matches!(
            method.as_str(),
            "keyboard-interactive" | "keyboardinteractive" | "kbdinteractive" | "kbd-interactive"
        )
    }) {
        return AuthMethod::KeyboardInteractive;
    }
    if options
        .identity_agent
        .as_deref()
        .is_some_and(|value| !value.eq_ignore_ascii_case("none"))
    {
        return AuthMethod::Agent;
    }
    if !preferred.is_empty() && preferred.iter().all(|method| method == "publickey") {
        return AuthMethod::Key;
    }
    AuthMethod::Password
}

fn split_openssh_directive(tokens: &[String]) -> (String, Vec<String>) {
    let first = &tokens[0];
    if let Some((keyword, value)) = first.split_once('=') {
        let mut args = Vec::new();
        if !value.is_empty() {
            args.push(value.to_owned());
        }
        args.extend_from_slice(&tokens[1..]);
        (keyword.to_owned(), args)
    } else {
        (first.clone(), tokens[1..].to_vec())
    }
}

fn tokenize_openssh_line(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut characters = line.chars().peekable();
    while let Some(character) = characters.next() {
        if let Some(active_quote) = quote {
            if character == active_quote {
                quote = None;
            } else if character == '\\' && active_quote == '"' {
                if let Some(next) = characters.next() {
                    current.push(next);
                }
            } else {
                current.push(character);
            }
            continue;
        }
        match character {
            '\'' | '"' => quote = Some(character),
            '#' if current.is_empty() => break,
            character if character.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(character),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

pub fn export_openssh_config(entries: &[HostCatalogEntry]) -> Result<String, OrbitError> {
    validate_catalog(entries)?;
    let mut names = Vec::new();
    let mut output = String::new();
    for entry in entries {
        if entry.protocol != MachineProtocol::Ssh {
            continue;
        }
        let alias = entry.name.trim();
        if alias.is_empty()
            || alias.starts_with('-')
            || alias.contains('*')
            || alias.contains('?')
            || alias
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
        {
            return Err(OrbitError::invalid_argument(format!(
                "主机名无法导出为 OpenSSH Host：{}",
                entry.name
            )));
        }
        if names.iter().any(|name: &String| name == alias) {
            return Err(OrbitError::invalid_argument(format!(
                "OpenSSH 主机别名重复：{alias}"
            )));
        }
        names.push(alias.to_owned());
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(&format!("Host {alias}\n"));
        output.push_str(&format!("  HostName {}\n", entry.host));
        output.push_str(&format!("  Port {}\n", entry.port));
        if !entry.user.is_empty() {
            output.push_str(&format!("  User {}\n", entry.user));
        }
        if !entry.key_path.is_empty() {
            output.push_str(&format!(
                "  IdentityFile {}\n",
                quote_openssh_value(&entry.key_path)
            ));
        }
        match entry.auth_method {
            AuthMethod::Agent => {
                if entry.identity_agent.trim().is_empty() {
                    output.push_str("  IdentityAgent SSH_AUTH_SOCK\n");
                }
                output.push_str("  PreferredAuthentications publickey\n");
            }
            AuthMethod::KeyboardInteractive => {
                output.push_str("  PreferredAuthentications keyboard-interactive,password\n");
            }
            AuthMethod::Key => {
                output.push_str("  PreferredAuthentications publickey\n");
            }
            AuthMethod::Password => {
                output.push_str("  PreferredAuthentications password\n");
            }
        }
        if !entry.identity_agent.trim().is_empty() {
            output.push_str(&format!(
                "  IdentityAgent {}\n",
                quote_openssh_value(entry.identity_agent.trim())
            ));
        }
        if entry.forward_agent == Some(true) {
            output.push_str("  ForwardAgent yes\n");
        }
        if !entry.proxy_jump.is_empty() {
            output.push_str(&format!("  ProxyJump {}\n", entry.proxy_jump));
        }
        if entry.outbound_proxy_mode == SshOutboundProxyMode::Command
            && !entry.outbound_proxy_command.trim().is_empty()
        {
            output.push_str(&format!(
                "  ProxyCommand {}\n",
                quote_openssh_value(entry.outbound_proxy_command.trim())
            ));
        }
        if let Some(value) = entry.server_alive_interval {
            output.push_str(&format!("  ServerAliveInterval {value}\n"));
        }
        if let Some(value) = entry.server_alive_count_max {
            output.push_str(&format!("  ServerAliveCountMax {value}\n"));
        }
        if let Some(value) = entry.identities_only {
            output.push_str(&format!(
                "  IdentitiesOnly {}\n",
                if value { "yes" } else { "no" }
            ));
        }
    }
    Ok(output)
}

fn quote_openssh_value(value: &str) -> String {
    if value
        .chars()
        .any(|character| character.is_whitespace() || matches!(character, '"' | '\''))
    {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SecretString;
    use crate::machine::MachineId;

    fn machine() -> Machine {
        Machine::create(
            MachineId::parse("host-a").expect("id"),
            MachineInput {
                name: Some("prod web".to_owned()),
                host: Some("web.example.com".to_owned()),
                port: Some(2222),
                user: Some("deploy".to_owned()),
                auth_method: Some("key".to_owned()),
                key_path: Some("~/.ssh/id_ed25519".to_owned()),
                auth_value: Some("private-key-secret".into()),
                key_pass: Some("key-passphrase".into()),
                sudo_password: Some("sudo-secret".into()),
                proxy_jump: Some("ops@jump.example.com:2200".to_owned()),
                group_id: Some("生产".to_owned()),
                remark: Some("面向公网, \"核心\"\n第二行".to_owned()),
                tags: Some(vec![
                    "web".to_owned(),
                    " Prod ".to_owned(),
                    "web".to_owned(),
                ]),
                server_alive_interval: Some(30),
                server_alive_count_max: Some(4),
                identities_only: Some(true),
                ..MachineInput::default()
            },
            1_000,
        )
        .expect("machine")
    }

    #[test]
    fn catalog_json_and_csv_never_export_secrets() {
        let machine = machine();
        assert_eq!(machine.tags, vec!["web".to_owned(), "Prod".to_owned()]);
        let json = export_catalog_json(std::slice::from_ref(&machine)).expect("json");
        let csv = export_catalog_csv(std::slice::from_ref(&machine)).expect("csv");
        for secret in [
            "private-key-secret",
            "key-passphrase",
            "sudo-secret",
            "authValueEnc",
            "keyPassEnc",
        ] {
            assert!(!json.contains(secret), "JSON leaked {secret}");
            assert!(!csv.contains(secret), "CSV leaked {secret}");
        }
        assert_eq!(
            import_catalog_json(&json).expect("import json"),
            vec![HostCatalogEntry::from_machine(&machine)]
        );
        assert_eq!(
            import_catalog_csv(&csv).expect("import csv"),
            vec![HostCatalogEntry::from_machine(&machine)]
        );
        let input = HostCatalogEntry::from_machine(&machine)
            .to_machine_input()
            .expect("machine input");
        assert_eq!(input.tags.as_ref().expect("tags").len(), 2);
        assert_eq!(input.server_alive_interval, Some(30));
        assert_eq!(input.identities_only, Some(true));
        assert!(input.auth_value.is_none());
        assert!(input.key_pass.is_none());
        assert!(input.sudo_password.is_none());
    }

    #[test]
    fn agent_and_keyboard_interactive_round_trip_all_catalog_formats() {
        let agent = Machine::create(
            MachineId::parse("agent-host").expect("id"),
            MachineInput {
                name: Some("agent-host".to_owned()),
                host: Some("agent.example.com".to_owned()),
                auth_method: Some("publickey_agent".to_owned()),
                auth_value: Some("must-not-export-agent-secret".into()),
                identities_only: Some(true),
                ..MachineInput::default()
            },
            1,
        )
        .expect("agent machine");
        let interactive = Machine::create(
            MachineId::parse("mfa-host").expect("id"),
            MachineInput {
                name: Some("mfa-host".to_owned()),
                host: Some("mfa.example.com".to_owned()),
                auth_method: Some("mfa".to_owned()),
                auth_value: Some("fallback-password-secret".into()),
                key_path: Some("/tmp/unused-key".to_owned()),
                ..MachineInput::default()
            },
            2,
        )
        .expect("interactive machine");
        let machines = vec![agent, interactive];

        let json = export_catalog_json(&machines).expect("json");
        let csv = export_catalog_csv(&machines).expect("csv");
        let openssh = export_catalog(&machines, HostCatalogExportFormat::OpenSsh).expect("ssh");
        for secret in ["must-not-export-agent-secret", "fallback-password-secret"] {
            assert!(!json.contains(secret));
            assert!(!csv.contains(secret));
            assert!(!openssh.contains(secret));
        }
        assert!(json.contains("\"auth_method\": \"agent\""));
        assert!(json.contains("\"auth_method\": \"keyboard_interactive\""));
        assert!(csv.contains("\"agent\""));
        assert!(csv.contains("\"keyboard_interactive\""));
        assert!(openssh.contains("IdentityAgent SSH_AUTH_SOCK"));
        assert!(openssh.contains("PreferredAuthentications keyboard-interactive,password"));

        let expected = machines
            .iter()
            .map(HostCatalogEntry::from_machine)
            .collect::<Vec<_>>();
        assert_eq!(import_catalog_json(&json).expect("json import"), expected);
        assert_eq!(import_catalog_csv(&csv).expect("csv import"), expected);
        let imported_ssh =
            import_catalog(HostCatalogExportFormat::OpenSsh, &openssh).expect("ssh import");
        assert_eq!(imported_ssh.len(), 2);
        let reimported_agent = imported_ssh
            .iter()
            .find(|entry| entry.name == "agent-host")
            .expect("agent host");
        assert_eq!(reimported_agent.auth_method, AuthMethod::Agent);
        assert_eq!(reimported_agent.identities_only, Some(true));
        let reimported_interactive = imported_ssh
            .iter()
            .find(|entry| entry.name == "mfa-host")
            .expect("mfa host");
        assert_eq!(
            reimported_interactive.auth_method,
            AuthMethod::KeyboardInteractive
        );
        assert!(reimported_interactive.key_path.is_empty());

        for entry in imported_ssh {
            let input = entry.to_machine_input().expect("machine input");
            assert!(input.auth_value.is_none());
            let rebuilt = Machine::create(MachineId::parse("rebuilt").expect("id"), input, 3)
                .expect("rebuilt machine");
            assert_eq!(rebuilt.auth_method, entry.auth_method);
            assert!(rebuilt.credentials.auth_value.is_empty());
        }
    }

    #[test]
    fn openssh_import_handles_defaults_duplicates_and_lists() {
        let config = r#"
ConnectionAttempts 3
Host *
  ServerAliveInterval 15

Host web
  HostName Web.Example.com
  User deploy
  Port 2222
  IdentityFile "~/.ssh/My Key"
  ProxyJump ops@jump.example.com:2200
  ServerAliveInterval 30
  ServerAliveCountMax 4
  IdentitiesOnly yes

Host web db
  HostName db.example.com
  User postgres

Match exec "true"
  User ignored

Host web
  User ignored-later
"#;
        let entries = import_openssh_config(config).expect("import");
        assert_eq!(entries.len(), 2);
        let web = entries
            .iter()
            .find(|entry| entry.name == "web")
            .expect("web");
        assert_eq!(web.host, "web.example.com");
        assert_eq!(web.port, 2222);
        assert_eq!(web.user, "deploy");
        assert_eq!(web.key_path, "~/.ssh/My Key");
        assert_eq!(web.proxy_jump, "ops@jump.example.com:2200");
        assert_eq!(web.server_alive_interval, Some(30));
        assert_eq!(web.server_alive_count_max, Some(4));
        assert_eq!(web.identities_only, Some(true));

        let db = entries.iter().find(|entry| entry.name == "db").expect("db");
        assert_eq!(db.host, "db.example.com");
        assert_eq!(db.user, "postgres");
        assert_eq!(db.server_alive_interval, Some(15));

        let exported = export_openssh_config(&entries).expect("export");
        let reimported = import_openssh_config(&exported).expect("reimport");
        assert_eq!(reimported.len(), 2);
        assert_eq!(reimported[0].name, "web");
        assert_eq!(reimported[0].server_alive_interval, Some(30));
        assert_eq!(reimported[0].identities_only, Some(true));
    }

    #[test]
    fn import_rejects_unsafe_and_oversized_values() {
        assert!(import_openssh_config("Host bad\n  HostName host;rm -rf /\n").is_err());
        assert!(import_catalog_json("not json").is_err());
        let entry = HostCatalogEntry {
            name: "bad name".to_owned(),
            host: "example.com".to_owned(),
            port: 22,
            protocol: MachineProtocol::Ssh,
            user: "root".to_owned(),
            auth_method: AuthMethod::Password,
            key_path: String::new(),
            proxy_jump: String::new(),
            group_id: String::new(),
            remark: String::new(),
            tags: Vec::new(),
            is_top: false,
            position: 0,
            login_shell: String::new(),
            server_alive_interval: None,
            server_alive_count_max: None,
            identities_only: None,
            identity_agent: String::new(),
            forward_agent: None,
            outbound_proxy_mode: SshOutboundProxyMode::Direct,
            outbound_proxy_host: String::new(),
            outbound_proxy_port: 0,
            outbound_proxy_username: String::new(),
            outbound_proxy_command: String::new(),
        };
        assert!(export_openssh_config(&[entry]).is_err());
    }

    #[test]
    fn protocol_entries_round_trip_json_csv_and_openssh_boundaries() {
        let machines = [
            Machine::create(
                MachineId::parse("ssh-node").expect("id"),
                MachineInput {
                    name: Some("ssh-node".to_owned()),
                    host: Some("ssh.example.com".to_owned()),
                    protocol: Some("sftp".to_owned()),
                    auth_method: Some("key".to_owned()),
                    key_path: Some("/tmp/id_ed25519".to_owned()),
                    ..MachineInput::default()
                },
                1,
            )
            .expect("ssh"),
            Machine::create(
                MachineId::parse("ftp-node").expect("id"),
                MachineInput {
                    name: Some("ftp-node".to_owned()),
                    host: Some("ftp.example.com".to_owned()),
                    protocol: Some("ftp".to_owned()),
                    user: Some("alice".to_owned()),
                    auth_value: Some("ftp-secret".into()),
                    ..MachineInput::default()
                },
                2,
            )
            .expect("ftp"),
            Machine::create(
                MachineId::parse("ftps-node").expect("id"),
                MachineInput {
                    name: Some("ftps-node".to_owned()),
                    host: Some("ftps.example.com".to_owned()),
                    protocol: Some("ftps".to_owned()),
                    user: Some("secure".to_owned()),
                    auth_value: Some("ftps-secret".into()),
                    ..MachineInput::default()
                },
                3,
            )
            .expect("ftps"),
            Machine::create(
                MachineId::parse("telnet-node").expect("id"),
                MachineInput {
                    name: Some("telnet-node".to_owned()),
                    host: Some("telnet.example.com".to_owned()),
                    protocol: Some("telnet".to_owned()),
                    user: Some("guest".to_owned()),
                    ..MachineInput::default()
                },
                4,
            )
            .expect("telnet"),
        ];
        let expected = machines
            .iter()
            .map(HostCatalogEntry::from_machine)
            .collect::<Vec<_>>();
        assert_eq!(
            expected
                .iter()
                .map(|entry| entry.protocol)
                .collect::<Vec<_>>(),
            vec![
                MachineProtocol::Ssh,
                MachineProtocol::Ftp,
                MachineProtocol::Ftps,
                MachineProtocol::Telnet,
            ]
        );
        for entry in &expected {
            assert_eq!(
                entry
                    .to_machine_input()
                    .expect("machine input")
                    .protocol
                    .as_deref(),
                Some(entry.protocol.as_str())
            );
        }

        let json = export_catalog_json(&machines).expect("json export");
        let csv = export_catalog_csv(&machines).expect("csv export");
        assert!(json.contains("\"protocol\": \"ftp\""));
        assert!(csv.lines().next().expect("header").contains("protocol"));
        assert!(!json.contains("ftp-secret"));
        assert!(!csv.contains("ftp-secret"));
        assert_eq!(import_catalog_json(&json).expect("json import"), expected);
        assert_eq!(import_catalog_csv(&csv).expect("csv import"), expected);

        let openssh =
            export_catalog(&machines, HostCatalogExportFormat::OpenSsh).expect("openssh export");
        assert!(openssh.contains("Host ssh-node"));
        assert!(openssh.contains("Port 22"));
        assert!(!openssh.contains("ftp-node"));
        assert!(!openssh.contains("ftps-node"));
        assert!(!openssh.contains("telnet-node"));
        let imported =
            import_catalog(HostCatalogExportFormat::OpenSsh, &openssh).expect("openssh import");
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].name, "ssh-node");
        assert_eq!(imported[0].protocol, MachineProtocol::Ssh);

        let mut legacy_json: serde_json::Value = serde_json::from_str(&json).expect("json value");
        legacy_json["hosts"][0]
            .as_object_mut()
            .expect("entry object")
            .remove("protocol");
        let legacy_entries =
            import_catalog_json(&legacy_json.to_string()).expect("legacy json import");
        assert_eq!(legacy_entries[0].protocol, MachineProtocol::Ssh);

        let legacy_csv =
            import_catalog_csv("name,host,port\nlegacy-host,legacy.example.com,2200\n")
                .expect("legacy csv import");
        assert_eq!(legacy_csv.len(), 1);
        assert_eq!(legacy_csv[0].protocol, MachineProtocol::Ssh);
        assert_eq!(legacy_csv[0].auth_method, AuthMethod::Password);

        let mut invalid_json: serde_json::Value = serde_json::from_str(&json).expect("json value");
        invalid_json["hosts"][1]["auth_method"] = serde_json::Value::String("agent".to_owned());
        assert!(import_catalog_json(&invalid_json.to_string()).is_err());
    }

    #[test]
    fn openssh_export_preserves_identity_agent_proxy_command_and_forward_agent() {
        let machine = Machine::create(
            MachineId::parse("proxied").expect("id"),
            MachineInput {
                name: Some("proxied".to_owned()),
                host: Some("target.example.com".to_owned()),
                user: Some("ops".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("login-secret")),
                identity_agent: Some("~/.ssh/custom-agent.sock".to_owned()),
                forward_agent: Some(true),
                outbound_proxy_mode: Some("command".to_owned()),
                outbound_proxy_command: Some("ssh -W %h:%p bastion".to_owned()),
                ..MachineInput::default()
            },
            1,
        )
        .expect("machine");
        let entry = HostCatalogEntry::from_machine(&machine);
        let exported = export_openssh_config(&[entry]).expect("export");
        assert!(exported.contains("IdentityAgent ~/.ssh/custom-agent.sock"));
        assert!(exported.contains("ForwardAgent yes"));
        assert!(exported.contains("ProxyCommand"));
        assert!(exported.contains("%h"));
        let imported = import_openssh_config(&exported).expect("import");
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].identity_agent, "~/.ssh/custom-agent.sock");
        assert_eq!(imported[0].forward_agent, Some(true));
        assert_eq!(
            imported[0].outbound_proxy_mode,
            SshOutboundProxyMode::Command
        );
        assert_eq!(imported[0].outbound_proxy_command, "ssh -W %h:%p bastion");
    }
}

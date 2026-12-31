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
}

impl AuthMethod {
    pub fn parse(value: Option<&str>) -> Result<Self, OrbitError> {
        let normalized = value.unwrap_or("password").trim().to_ascii_lowercase();
        match normalized.as_str() {
            "" | "password" | "pass" => Ok(Self::Password),
            "key" | "publickey" | "private_key" => Ok(Self::Key),
            _ => Err(OrbitError::invalid_argument("不支持的验证方式")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Key => "key",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    pub auth_value: SecretString,
    pub key_path: String,
    pub key_pass: SecretString,
    pub sudo_password: SecretString,
}

impl Credentials {
    pub fn has_credential(&self) -> bool {
        !self.auth_value.is_empty() || !self.key_path.is_empty() || !self.key_pass.is_empty()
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MachineInput {
    pub name: Option<String>,
    pub host: Option<String>,
    pub port: Option<u32>,
    pub user: Option<String>,
    pub auth_method: Option<String>,
    pub auth_value: Option<SecretString>,
    pub key_path: Option<String>,
    pub key_pass: Option<SecretString>,
    pub proxy_jump: Option<String>,
    pub group_id: Option<String>,
    pub remark: Option<String>,
    pub is_top: Option<bool>,
    pub position: Option<i64>,
    pub sudo_password: Option<SecretString>,
    pub login_shell: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub id: MachineId,
    pub name: String,
    pub host: String,
    pub port: u16,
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
    pub created_at: i64,
    pub updated_at: i64,
    pub login_shell: String,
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
    pub created_at: i64,
    pub updated_at: i64,
    pub has_credential: bool,
    pub has_sudo_password: bool,
    pub login_shell: String,
}

impl Machine {
    pub fn create(id: MachineId, input: MachineInput, now: i64) -> Result<Self, OrbitError> {
        let host = normalize_host(input.host.as_deref().unwrap_or(""))?;
        let port = normalize_port(input.port.unwrap_or(22))?;
        let user = normalize_user(input.user.as_deref().unwrap_or("root"))?;
        let auth_method = AuthMethod::parse(input.auth_method.as_deref())?;
        let proxy_jump = ProxyJump::parse(input.proxy_jump.as_deref().unwrap_or(""))?;

        let credentials = Credentials {
            auth_value: input.auth_value.unwrap_or_default(),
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
            sudo_password: input.sudo_password.unwrap_or_default(),
        };

        Ok(Self {
            id,
            name: input.name.unwrap_or_default().trim().to_owned(),
            host,
            port,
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
            created_at: now,
            updated_at: now,
            login_shell: input.login_shell.unwrap_or_default(),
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

        let next_auth_method = match input.auth_method.as_deref() {
            Some(value) => AuthMethod::parse(Some(value))?,
            None => next.auth_method,
        };
        let same_kind = previous.auth_method == next_auth_method;
        if same_kind {
            if let Some(value) = input.auth_value {
                next.credentials.auth_value = value;
            }
            if let Some(value) = input.key_path {
                next.credentials.key_path = value.trim().to_owned();
            }
            if let Some(value) = input.key_pass {
                next.credentials.key_pass = value;
            }
        } else {
            next.credentials.auth_value = input.auth_value.unwrap_or_default();
            next.credentials.key_path = if next_auth_method == AuthMethod::Key {
                input
                    .key_path
                    .map(|value| value.trim().to_owned())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            next.credentials.key_pass = if next_auth_method == AuthMethod::Key {
                input.key_pass.unwrap_or_default()
            } else {
                SecretString::default()
            };
        }
        next.auth_method = next_auth_method;

        if let Some(proxy_jump) = input.proxy_jump {
            next.proxy_jump = ProxyJump::parse(&proxy_jump)?;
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
        if let Some(sudo_password) = input.sudo_password {
            next.credentials.sudo_password = sudo_password;
        }
        if let Some(login_shell) = input.login_shell {
            next.login_shell = login_shell.trim().to_owned();
        }
        next.validate_password_length()?;

        let target_changed = previous.host != next.host
            || previous.port != next.port
            || previous.proxy_jump != next.proxy_jump;
        let identity_changed =
            previous.user != next.user || previous.auth_method != next.auth_method;
        let credentials_changed = previous.credentials.auth_value != next.credentials.auth_value
            || previous.credentials.key_path != next.credentials.key_path
            || previous.credentials.key_pass != next.credentials.key_pass;
        let changed = target_changed || identity_changed || credentials_changed;

        if target_changed {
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
            created_at: self.created_at,
            updated_at: self.updated_at,
            has_credential: self.credentials.has_credential(),
            has_sudo_password: self.credentials.has_sudo_password(),
            login_shell: self.login_shell.clone(),
        }
    }

    fn validate_password_length(&self) -> Result<(), OrbitError> {
        if self.auth_method == AuthMethod::Password
            && self.credentials.auth_value.char_len() > MAX_PASSWORD_CHARS
        {
            return Err(OrbitError::invalid_argument("登录密码过长"));
        }
        Ok(())
    }

    fn clear_status(&mut self) {
        self.status = MachineStatus::Unchecked;
        self.last_checked_at = None;
        self.latency_ms = None;
        self.refresh_error.clear();
    }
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
}

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use orbit_core::ports::NodeRepository;
use orbit_domain::{AuthMethod, Machine, MachineId, MachineProtocol, MachineStatus};
use orbit_platform::browser_manager::{
    BrowserMachine, BrowserManager, BrowserManagerConfig, BrowserManagerError, MachineResolver,
};
use orbit_transport::{
    DirectTcpIpConnector, HostKeyPolicy, MAX_PROXY_JUMP_HOPS, SocksConfig, SshAuth, SshConfig,
    SshConnection, SshConnectorFactory, SshEndpoint, SshOutboundProxy, SshTunnelProvider,
    TransportError, known_host_pin,
};
use tokio_util::sync::CancellationToken;

use crate::auth::{
    AuthPromptPolicy, INTERACTIVE_AUTH_HANDSHAKE_TIMEOUT, TerminalAuthHandle,
    interactive_auth_channel,
};
use crate::error::RuntimeError;

const MAX_PRIVATE_KEY_BYTES: u64 = 1024 * 1024;

pub(crate) struct WorkspaceMachineResolver {
    repository: Arc<dyn NodeRepository>,
}

impl WorkspaceMachineResolver {
    pub(crate) fn new(repository: Arc<dyn NodeRepository>) -> Self {
        Self { repository }
    }
}

#[async_trait]
impl MachineResolver for WorkspaceMachineResolver {
    async fn resolve(
        &self,
        machine_id: &str,
    ) -> Result<Option<BrowserMachine>, BrowserManagerError> {
        let id = MachineId::parse(machine_id)
            .map_err(|_| BrowserManagerError::InvalidArgument("节点标识无效".to_owned()))?;
        let machine =
            self.repository.get(&id).await.map_err(|error| {
                BrowserManagerError::MachineResolveFailed(error.code.to_string())
            })?;
        Ok(machine.map(|machine| BrowserMachine {
            id: machine.id.to_string(),
            name: machine.name.clone(),
            online: machine.status == MachineStatus::Online,
        }))
    }
}

pub(crate) struct NodeSshConnectorFactory {
    repository: Arc<dyn NodeRepository>,
    known_hosts_file: PathBuf,
}

impl NodeSshConnectorFactory {
    pub(crate) fn new(
        repository: Arc<dyn NodeRepository>,
        known_hosts_file: impl Into<PathBuf>,
    ) -> Self {
        Self {
            repository,
            known_hosts_file: known_hosts_file.into(),
        }
    }
}

#[async_trait]
impl SshConnectorFactory for NodeSshConnectorFactory {
    async fn connect(
        &self,
        machine_id: &str,
        cancel: CancellationToken,
    ) -> Result<Arc<dyn DirectTcpIpConnector>, TransportError> {
        let id = MachineId::parse(machine_id)
            .map_err(|_| TransportError::UnknownMachine(machine_id.to_owned()))?;
        let machine = self
            .repository
            .get(&id)
            .await
            .map_err(|error| TransportError::Ssh(format!("读取节点配置失败: {}", error.code)))?
            .ok_or_else(|| TransportError::UnknownMachine(machine_id.to_owned()))?;
        if machine.status != MachineStatus::Online {
            return Err(TransportError::MachineOffline);
        }
        ensure_ssh_machine(&machine)?;
        let config =
            build_ssh_config_resolved(self.repository.as_ref(), &machine, &self.known_hosts_file)
                .await?;
        let connection = SshConnection::connect(&config, cancel).await?;
        Ok(Arc::new(connection))
    }
}

pub(crate) fn build_browser_manager(
    repository: Arc<dyn NodeRepository>,
    data_directory: &Path,
) -> BrowserManager {
    let resolver = Arc::new(WorkspaceMachineResolver::new(Arc::clone(&repository)));
    let factory = Arc::new(NodeSshConnectorFactory::new(
        repository,
        data_directory.join("known-hosts"),
    ));
    let tunnel = Arc::new(SshTunnelProvider::new(factory, SocksConfig::default()));
    BrowserManager::new(BrowserManagerConfig::new(data_directory), tunnel, resolver)
}

pub(crate) fn browser_runtime() -> Result<&'static tokio::runtime::Runtime, RuntimeError> {
    static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
    match RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("orbitdesk-io")
            .enable_all()
            .build()
            .map_err(|error| error.to_string())
    }) {
        Ok(runtime) => Ok(runtime),
        Err(message) => Err(RuntimeError::Internal(format!(
            "无法创建后台 Tokio 运行时: {message}"
        ))),
    }
}

pub(crate) fn build_ssh_config(
    machine: &Machine,
    known_hosts_file: &Path,
) -> Result<SshConfig, TransportError> {
    if !machine.proxy_jump.is_empty() {
        return Err(TransportError::ProxyJumpUnsupported);
    }
    build_direct_ssh_config(machine, known_hosts_file, &AuthPromptPolicy::Automatic)
}

/// Expands a saved node's ProxyJump chain through the workspace repository.
/// Each hop is resolved by host/port/user, receives its own pinned host key,
/// authentication, and keepalive settings, and is added in client-to-target
/// order. Missing, ambiguous, cyclic, and over-limit chains fail closed.
pub(crate) async fn build_ssh_config_resolved(
    repository: &dyn NodeRepository,
    machine: &Machine,
    known_hosts_file: &Path,
) -> Result<SshConfig, TransportError> {
    build_ssh_config_resolved_with_policy(
        repository,
        machine,
        known_hosts_file,
        &AuthPromptPolicy::Automatic,
    )
    .await
}

pub(crate) async fn build_terminal_ssh_config_resolved(
    repository: &dyn NodeRepository,
    machine: &Machine,
    known_hosts_file: &Path,
) -> Result<(SshConfig, TerminalAuthHandle), TransportError> {
    let (policy, handle) = interactive_auth_channel();
    let config =
        build_ssh_config_resolved_with_policy(repository, machine, known_hosts_file, &policy)
            .await?;
    Ok((config, handle))
}

async fn build_ssh_config_resolved_with_policy(
    repository: &dyn NodeRepository,
    machine: &Machine,
    known_hosts_file: &Path,
    policy: &AuthPromptPolicy,
) -> Result<SshConfig, TransportError> {
    if machine.proxy_jump.is_empty() {
        return build_direct_ssh_config(machine, known_hosts_file, policy);
    }
    let nodes = repository
        .list()
        .await
        .map_err(|error| TransportError::Ssh(format!("读取跳板机节点失败: {}", error.code)))?;
    let mut resolver = ProxyJumpResolver::new(&nodes);
    let chain = resolver.resolve_chain(machine)?;
    build_chain_ssh_config(&chain, known_hosts_file, policy)
}

pub(crate) async fn validate_proxy_jump_chain(
    repository: &dyn NodeRepository,
    machine: &Machine,
) -> Result<(), TransportError> {
    if machine.proxy_jump.is_empty() {
        return Ok(());
    }
    let nodes = repository
        .list()
        .await
        .map_err(|error| TransportError::Ssh(format!("读取跳板机节点失败: {}", error.code)))?;
    let mut resolver = ProxyJumpResolver::new(&nodes);
    let _ = resolver.resolve_chain(machine)?;
    Ok(())
}

fn build_direct_ssh_config(
    machine: &Machine,
    known_hosts_file: &Path,
    policy: &AuthPromptPolicy,
) -> Result<SshConfig, TransportError> {
    ensure_ssh_machine(machine)?;
    let endpoint = SshEndpoint::new(&machine.host, machine.port, &machine.user)?;
    let auth = build_auth(machine, policy)?;
    let fingerprint = if machine.host_key.fingerprint.trim().is_empty() {
        known_host_pin(known_hosts_file, &machine.host, machine.port)?.ok_or_else(|| {
            TransportError::HostKeyUnknown {
                host: machine.host.clone(),
                port: machine.port,
            }
        })?
    } else {
        machine.host_key.fingerprint.trim().to_owned()
    };
    let host_key = HostKeyPolicy::pinned_sha256(fingerprint)?;
    let mut config =
        SshConfig::new(endpoint, auth, host_key)?.with_identities_only(machine.identities_only);
    if !machine.identity_agent.is_empty() {
        config = config.with_agent_socket(machine.identity_agent.clone());
    }
    config = config.with_agent_forwarding(machine.forward_agent);
    let username = (!machine.outbound_proxy_username.is_empty())
        .then_some(machine.outbound_proxy_username.as_str());
    let password = username.map(|_| machine.credentials.proxy_password.expose());
    config = match machine.outbound_proxy_mode {
        orbit_domain::SshOutboundProxyMode::Direct => config,
        orbit_domain::SshOutboundProxyMode::Socks5 => {
            config.with_outbound_proxy(SshOutboundProxy::socks5_with_auth(
                &machine.outbound_proxy_host,
                machine.outbound_proxy_port,
                username,
                password,
            )?)
        }
        orbit_domain::SshOutboundProxyMode::HttpConnect => {
            config.with_outbound_proxy(SshOutboundProxy::http_connect_with_auth(
                &machine.outbound_proxy_host,
                machine.outbound_proxy_port,
                username,
                password,
            )?)
        }
        orbit_domain::SshOutboundProxyMode::Command => {
            config.with_outbound_proxy(SshOutboundProxy::command(&machine.outbound_proxy_command)?)
        }
    };
    if policy.is_interactive() && matches!(&config.auth, SshAuth::KeyboardInteractive { .. }) {
        config.timeouts.handshake = INTERACTIVE_AUTH_HANDSHAKE_TIMEOUT;
    }
    config.timeouts.keepalive_interval = (machine.server_alive_interval > 0)
        .then(|| std::time::Duration::from_secs(u64::from(machine.server_alive_interval)));
    config.timeouts.keepalive_max = usize::try_from(machine.server_alive_count_max).unwrap_or(3);
    Ok(config)
}

fn ensure_ssh_machine(machine: &Machine) -> Result<(), TransportError> {
    if machine.protocol == MachineProtocol::Ssh {
        return Ok(());
    }
    Err(TransportError::Ssh(format!(
        "{} 节点（{}）不支持 SSH 隧道、浏览器、远程桌面、系统中心或转发",
        machine.protocol.label(),
        machine.protocol.as_str()
    )))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProxyJumpHop {
    label: String,
    user: Option<String>,
    host: String,
    port: u16,
}

struct ProxyJumpResolver<'a> {
    nodes: &'a [Machine],
    visited_ids: HashSet<String>,
    visited_endpoints: HashSet<(String, u16, String)>,
    hop_count: usize,
}

impl<'a> ProxyJumpResolver<'a> {
    fn new(nodes: &'a [Machine]) -> Self {
        Self {
            nodes,
            visited_ids: HashSet::new(),
            visited_endpoints: HashSet::new(),
            hop_count: 0,
        }
    }

    fn resolve_chain(&mut self, machine: &Machine) -> Result<Vec<Machine>, TransportError> {
        self.visit(machine)?;
        let hops = parse_proxy_jump_hops(machine.proxy_jump.as_str())?;
        let mut chain = Vec::new();
        for hop in hops {
            if self.hop_count >= MAX_PROXY_JUMP_HOPS {
                return Err(TransportError::ProxyJumpLimitExceeded {
                    max: MAX_PROXY_JUMP_HOPS,
                });
            }
            self.hop_count += 1;
            let matches = self
                .nodes
                .iter()
                .filter(|candidate| hop_matches(candidate, &hop))
                .collect::<Vec<_>>();
            let hop_machine = match matches.as_slice() {
                [] => return Err(TransportError::ProxyJumpMissing { hop: hop.label }),
                [single] => *single,
                _ => return Err(TransportError::ProxyJumpAmbiguous { hop: hop.label }),
            };
            let mut prefix = self.resolve_chain(hop_machine)?;
            chain.append(&mut prefix);
        }
        chain.push(machine.clone());
        Ok(chain)
    }

    fn visit(&mut self, machine: &Machine) -> Result<(), TransportError> {
        let endpoint = (
            machine.host.to_ascii_lowercase(),
            machine.port,
            machine.user.clone(),
        );
        if !self.visited_ids.insert(machine.id.to_string())
            || !self.visited_endpoints.insert(endpoint)
        {
            return Err(TransportError::ProxyJumpCycle {
                hop: format!("{}@{}:{}", machine.user, machine.host, machine.port),
            });
        }
        Ok(())
    }
}

fn parse_proxy_jump_hops(raw: &str) -> Result<Vec<ProxyJumpHop>, TransportError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    raw.split(',').map(parse_proxy_jump_hop).collect()
}

fn parse_proxy_jump_hop(raw: &str) -> Result<ProxyJumpHop, TransportError> {
    let label = raw.trim();
    if label.is_empty() || label.starts_with('-') || label.len() > 2_048 {
        return Err(TransportError::InvalidEndpoint);
    }
    let (user, target) = match label.split_once('@') {
        Some((user, target)) if !target.contains('@') => (Some(user), target),
        Some(_) => return Err(TransportError::InvalidEndpoint),
        None => (None, label),
    };
    if target.is_empty() || target.starts_with('-') {
        return Err(TransportError::InvalidEndpoint);
    }
    let (host, port) = if let Some(rest) = target.strip_prefix('[') {
        let (host, tail) = rest
            .split_once(']')
            .ok_or(TransportError::InvalidEndpoint)?;
        let port = if tail.is_empty() {
            22
        } else {
            parse_proxy_jump_port(
                tail.strip_prefix(':')
                    .ok_or(TransportError::InvalidEndpoint)?,
            )?
        };
        (host, port)
    } else {
        match target.matches(':').count() {
            0 => (target, 22),
            1 => {
                let (host, port) = target
                    .split_once(':')
                    .ok_or(TransportError::InvalidEndpoint)?;
                (host, parse_proxy_jump_port(port)?)
            }
            _ => (target, 22),
        }
    };
    if host.is_empty() {
        return Err(TransportError::InvalidEndpoint);
    }
    let placeholder_user = user.map(str::trim).filter(|value| !value.is_empty());
    let endpoint = SshEndpoint::new(host, port, placeholder_user.unwrap_or("orbitdesk-hop"))?;
    Ok(ProxyJumpHop {
        label: label.to_owned(),
        user: placeholder_user.map(|_| endpoint.user().to_owned()),
        host: endpoint.host().to_owned(),
        port: endpoint.port(),
    })
}

fn parse_proxy_jump_port(raw: &str) -> Result<u16, TransportError> {
    raw.parse::<u16>()
        .ok()
        .filter(|port| *port > 0)
        .ok_or(TransportError::InvalidEndpoint)
}

fn hop_matches(machine: &Machine, hop: &ProxyJumpHop) -> bool {
    machine.host.eq_ignore_ascii_case(&hop.host)
        && machine.port == hop.port
        && hop.user.as_ref().is_none_or(|user| machine.user == *user)
}

fn build_chain_ssh_config(
    chain: &[Machine],
    known_hosts_file: &Path,
    policy: &AuthPromptPolicy,
) -> Result<SshConfig, TransportError> {
    let Some((target, jumps)) = chain.split_last() else {
        return Err(TransportError::InvalidEndpoint);
    };
    let mut upstream = None;
    for jump in jumps {
        let config = build_direct_ssh_config(jump, known_hosts_file, policy)?;
        upstream = Some(match upstream {
            Some(previous) => config.via(previous),
            None => config,
        });
    }
    let target = build_direct_ssh_config(target, known_hosts_file, policy)?;
    Ok(match upstream {
        Some(upstream) => target.via(upstream),
        None => target,
    })
}

fn build_auth(machine: &Machine, policy: &AuthPromptPolicy) -> Result<SshAuth, TransportError> {
    match machine.auth_method {
        AuthMethod::Password => {
            let password = machine.credentials.auth_value.expose();
            if password.is_empty() {
                return Err(TransportError::InvalidCredentials);
            }
            Ok(SshAuth::password(password))
        }
        AuthMethod::Key => {
            let pem = if !machine.credentials.auth_value.is_empty() {
                machine.credentials.auth_value.expose().to_owned()
            } else {
                read_private_key(&machine.credentials.key_path)?
            };
            if pem.trim().is_empty() {
                return Err(TransportError::InvalidCredentials);
            }
            let passphrase = (!machine.credentials.key_pass.is_empty())
                .then(|| machine.credentials.key_pass.expose().to_owned());
            if machine.credentials.key_certificate.is_empty() {
                Ok(SshAuth::private_key(pem, passphrase))
            } else {
                Ok(SshAuth::private_key_certificate(
                    pem,
                    passphrase,
                    machine.credentials.key_certificate.expose().to_owned(),
                ))
            }
        }
        AuthMethod::Agent => Ok(SshAuth::agent()),
        AuthMethod::KeyboardInteractive => Ok(SshAuth::keyboard_interactive(
            "mfa",
            policy.responder(
                machine.credentials.auth_value.clone(),
                machine.credentials.totp_secret.clone(),
            ),
        )),
    }
}

fn read_private_key(value: &str) -> Result<String, TransportError> {
    let raw = value.trim();
    if raw.is_empty() {
        return Err(TransportError::InvalidCredentials);
    }
    let path = expand_home(raw);
    let metadata = fs::symlink_metadata(&path).map_err(|error| {
        TransportError::UnsafePrivateKey(format!("{}: {error}", path.display()))
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(TransportError::UnsafePrivateKey(format!(
            "{} 不是普通文件",
            path.display()
        )));
    }
    if metadata.len() > MAX_PRIVATE_KEY_BYTES {
        return Err(TransportError::UnsafePrivateKey(format!(
            "{} 超过 {} 字节上限",
            path.display(),
            MAX_PRIVATE_KEY_BYTES
        )));
    }
    fs::read_to_string(&path)
        .map_err(|error| TransportError::UnsafePrivateKey(format!("{}: {error}", path.display())))
}

fn expand_home(value: &str) -> PathBuf {
    if value == "~" {
        return home_directory().unwrap_or_else(|| PathBuf::from(value));
    }
    if let Some(rest) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
        && let Some(home) = home_directory()
    {
        return home.join(rest);
    }
    PathBuf::from(value)
}

fn home_directory() -> Option<PathBuf> {
    ["HOME", "USERPROFILE"]
        .into_iter()
        .find_map(|key| env::var_os(key).filter(|value| !value.is_empty()))
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::MemoryWorkspaceStore;
    use orbit_domain::{MachineInput, MachineStatusReport, SecretString};
    use orbit_transport::{KeyboardInteractivePrompt, upsert_known_host_key};
    use russh::keys::{Algorithm, PrivateKey};

    fn machine(method: &str) -> Machine {
        let mut machine = Machine::create(
            MachineId::parse("machine-a").unwrap(),
            MachineInput {
                name: Some("Production".to_owned()),
                host: Some("192.0.2.10".to_owned()),
                port: Some(2222),
                user: Some("ops".to_owned()),
                auth_method: Some(method.to_owned()),
                auth_value: Some(SecretString::from("secret-password")),
                key_path: Some("/tmp/id_ed25519".to_owned()),
                key_pass: Some(SecretString::from("key-passphrase")),
                ..MachineInput::default()
            },
            100,
        )
        .unwrap();
        machine.apply_status_report(
            MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(101),
                latency_ms: Some(12),
                refresh_error: None,
            },
            101,
        );
        machine
    }

    fn proxy_machine(
        id: &str,
        host: &str,
        port: u16,
        user: &str,
        proxy_jump: &str,
        fingerprint: &str,
        keepalive: u32,
    ) -> Machine {
        let mut machine = Machine::create(
            MachineId::parse(id).expect("machine id"),
            MachineInput {
                name: Some(id.to_owned()),
                host: Some(host.to_owned()),
                port: Some(u32::from(port)),
                user: Some(user.to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("jump-secret")),
                proxy_jump: Some(proxy_jump.to_owned()),
                server_alive_interval: Some(keepalive),
                server_alive_count_max: Some(4),
                ..MachineInput::default()
            },
            100,
        )
        .expect("proxy machine");
        machine.host_key.fingerprint = fingerprint.to_owned();
        machine
    }

    fn pin(character: char) -> String {
        format!("SHA256:{}", character.to_string().repeat(43))
    }

    #[test]
    fn proxy_jump_parser_preserves_hop_order_and_ipv6() {
        let hops = parse_proxy_jump_hops("jump1@10.0.0.1:2222,jump2@[2001:db8::2]:2202,10.0.0.3")
            .expect("hops");
        assert_eq!(hops.len(), 3);
        assert_eq!(
            (hops[0].user.as_deref(), hops[0].host.as_str(), hops[0].port),
            (Some("jump1"), "10.0.0.1", 2222)
        );
        assert_eq!(
            (hops[1].user.as_deref(), hops[1].host.as_str(), hops[1].port),
            (Some("jump2"), "2001:db8::2", 2202)
        );
        assert_eq!(
            (hops[2].user.as_deref(), hops[2].host.as_str(), hops[2].port),
            (None, "10.0.0.3", 22)
        );
    }

    #[test]
    fn password_config_requires_pin_and_redacts_credentials() {
        let directory = tempfile::tempdir().unwrap();
        let known_hosts = directory.path().join("known-hosts");
        let mut machine = machine("password");
        machine.host_key.fingerprint = format!("SHA256:{}", "A".repeat(43));
        let config = build_ssh_config(&machine, &known_hosts).unwrap();
        assert_eq!(config.endpoint.host(), "192.0.2.10");
        assert_eq!(config.endpoint.port(), 2222);
        assert_eq!(config.endpoint.user(), "ops");
        assert!(
            matches!(&config.auth, SshAuth::Password(secret) if secret.expose() == "secret-password")
        );
        assert!(!format!("{config:?}").contains("secret-password"));

        machine.host_key.fingerprint.clear();
        assert_eq!(
            build_ssh_config(&machine, &known_hosts).unwrap_err(),
            TransportError::HostKeyUnknown {
                host: "192.0.2.10".to_owned(),
                port: 2222
            }
        );
        machine.proxy_jump = orbit_domain::ProxyJump::parse("bastion.example:2222").unwrap();
        assert_eq!(
            build_ssh_config(&machine, &known_hosts).unwrap_err(),
            TransportError::ProxyJumpUnsupported
        );
    }

    #[test]
    fn agent_config_requires_no_secret_and_honors_identities_only() {
        let directory = tempfile::tempdir().unwrap();
        let known_hosts = directory.path().join("known-hosts");
        let mut machine = machine("agent");
        machine.host_key.fingerprint = pin('A');
        machine.identities_only = true;
        machine
            .validate_for_connection()
            .expect("agent requires no secret");

        let config = build_ssh_config(&machine, &known_hosts).expect("agent config");
        assert!(matches!(config.auth, SshAuth::Agent));
        assert!(config.identities_only);
        let debug = format!("{config:?}");
        assert!(!debug.contains("secret-password"));
        assert!(!debug.contains("key-passphrase"));
        assert!(!debug.contains("id_ed25519"));
    }

    #[test]
    fn keyboard_interactive_config_uses_safe_automatic_responses() {
        let directory = tempfile::tempdir().unwrap();
        let known_hosts = directory.path().join("known-hosts");
        let mut machine = machine("mfa");
        machine.host_key.fingerprint = pin('A');
        let config = build_ssh_config(&machine, &known_hosts).expect("interactive config");
        let debug = format!("{config:?}");
        assert!(debug.contains("KeyboardInteractive"));
        assert!(!debug.contains("secret-password"));
        assert_eq!(
            config.timeouts.handshake,
            orbit_transport::SshTimeouts::default().handshake
        );

        let SshAuth::KeyboardInteractive { name, responder } = &config.auth else {
            panic!("keyboard-interactive auth");
        };
        assert_eq!(name, "mfa");
        let password_prompt = [KeyboardInteractivePrompt {
            prompt: "Password:".to_owned(),
            echo: false,
        }];
        assert_eq!(
            futures::executor::block_on(responder.respond(&password_prompt)),
            Ok(vec!["secret-password".to_owned()])
        );

        for prompts in [
            vec![KeyboardInteractivePrompt {
                prompt: "OTP:".to_owned(),
                echo: false,
            }],
            vec![KeyboardInteractivePrompt {
                prompt: "Password:".to_owned(),
                echo: true,
            }],
            vec![KeyboardInteractivePrompt {
                prompt: "What is your favourite colour?".to_owned(),
                echo: false,
            }],
        ] {
            let error = futures::executor::block_on(responder.respond(&prompts))
                .expect_err("auto responder must reject unsafe prompts");
            assert_eq!(error, TransportError::KeyboardInteractiveResponderFailed);
            assert!(!format!("{error} {error:?}").contains("secret-password"));
            assert!(
                prompts
                    .iter()
                    .all(|prompt| !format!("{error} {error:?}").contains(&prompt.prompt))
            );
        }
    }

    #[test]
    fn keyboard_interactive_config_answers_saved_totp_and_redacts_secret() {
        const SECRET: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        let directory = tempfile::tempdir().unwrap();
        let known_hosts = directory.path().join("known-hosts");
        let mut machine = machine("mfa");
        machine.host_key.fingerprint = pin('A');
        machine.credentials.totp_secret = SecretString::from(SECRET);

        let config = build_ssh_config(&machine, &known_hosts).expect("totp config");
        let debug = format!("{config:?}");
        assert!(!debug.contains(SECRET));
        assert!(!debug.contains("secret-password"));

        let SshAuth::KeyboardInteractive { responder, .. } = &config.auth else {
            panic!("keyboard-interactive auth");
        };
        let answers = futures::executor::block_on(responder.respond(&[
            KeyboardInteractivePrompt {
                prompt: "Password:".to_owned(),
                echo: false,
            },
            KeyboardInteractivePrompt {
                prompt: "One-time password:".to_owned(),
                echo: false,
            },
        ]))
        .expect("password and TOTP");
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0], "secret-password");
        assert_eq!(answers[1].len(), 6);
        assert!(answers[1].bytes().all(|byte| byte.is_ascii_digit()));
    }

    #[test]
    fn known_hosts_fallback_and_key_file_are_used_safely() {
        let directory = tempfile::tempdir().unwrap();
        let known_hosts = directory.path().join("known-hosts");
        let mut rng = rand::rng();
        let server_key = PrivateKey::random(&mut rng, Algorithm::Ed25519).unwrap();
        let expected =
            upsert_known_host_key(&known_hosts, "192.0.2.10", 2222, server_key.public_key())
                .unwrap();
        let key_path = directory.path().join("id_ed25519");
        fs::write(
            &key_path,
            "-----BEGIN OPENSSH PRIVATE KEY-----\nfake\n-----END OPENSSH PRIVATE KEY-----\n",
        )
        .unwrap();

        let mut machine = machine("key");
        machine.credentials.auth_value = SecretString::default();
        machine.credentials.key_path = key_path.to_string_lossy().into_owned();
        let config = build_ssh_config(&machine, &known_hosts).unwrap();
        assert!(matches!(
            config.host_key,
            HostKeyPolicy::PinnedSha256(ref value) if value == &expected.fingerprint
        ));
        assert!(matches!(&config.auth, SshAuth::PrivateKey { .. }));
        assert!(!format!("{config:?}").contains("key-passphrase"));

        #[cfg(unix)]
        {
            let link = directory.path().join("link-key");
            std::os::unix::fs::symlink(&key_path, &link).unwrap();
            machine.credentials.key_path = link.to_string_lossy().into_owned();
            assert!(matches!(
                build_ssh_config(&machine, &known_hosts),
                Err(TransportError::UnsafePrivateKey(_))
            ));
        }
    }

    #[test]
    fn resolver_maps_online_state_and_missing_nodes() {
        let store = Arc::new(MemoryWorkspaceStore::default());
        let machine = machine("password");
        futures::executor::block_on(NodeRepository::insert(store.as_ref(), machine)).unwrap();
        let resolver = WorkspaceMachineResolver::new(store);
        let resolved = futures::executor::block_on(resolver.resolve("machine-a"))
            .unwrap()
            .unwrap();
        assert_eq!(
            resolved,
            BrowserMachine {
                id: "machine-a".to_owned(),
                name: "Production".to_owned(),
                online: true
            }
        );
        assert!(
            futures::executor::block_on(resolver.resolve("missing"))
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            futures::executor::block_on(resolver.resolve("bad id")),
            Err(BrowserManagerError::InvalidArgument(_))
        ));
    }

    #[test]
    fn proxy_jump_resolves_saved_hops_recursively_with_independent_config() {
        let store = Arc::new(MemoryWorkspaceStore::default());
        let hop_one = proxy_machine("hop-one", "10.0.0.1", 2222, "jump1", "", &pin('A'), 11);
        let hop_two = proxy_machine(
            "hop-two",
            "10.0.0.2",
            2202,
            "jump2",
            "jump1@10.0.0.1:2222",
            &pin('B'),
            22,
        );
        let target = proxy_machine(
            "target",
            "10.0.0.3",
            22,
            "root",
            "jump2@10.0.0.2:2202",
            &pin('C'),
            33,
        );
        for machine in [&hop_one, &hop_two, &target] {
            futures::executor::block_on(NodeRepository::insert(store.as_ref(), machine.clone()))
                .unwrap();
        }
        let directory = tempfile::tempdir().unwrap();
        let config = futures::executor::block_on(build_ssh_config_resolved(
            store.as_ref(),
            &target,
            &directory.path().join("known-hosts"),
        ))
        .expect("resolved chain");
        assert_eq!(config.endpoint.host(), "10.0.0.3");
        assert_eq!(config.jump_depth(), 2);
        let immediate = config.jump().expect("second hop");
        assert_eq!(immediate.endpoint.host(), "10.0.0.2");
        assert_eq!(immediate.endpoint.port(), 2202);
        assert_eq!(
            immediate.timeouts.keepalive_interval,
            Some(std::time::Duration::from_secs(22))
        );
        let outermost = immediate.jump().expect("first hop");
        assert_eq!(outermost.endpoint.host(), "10.0.0.1");
        assert_eq!(outermost.endpoint.user(), "jump1");
        assert_eq!(
            outermost.timeouts.keepalive_interval,
            Some(std::time::Duration::from_secs(11))
        );
        assert!(outermost.jump().is_none());
    }

    #[test]
    fn proxy_jump_reports_missing_ambiguous_cycles_and_unpinned_hops() {
        let directory = tempfile::tempdir().unwrap();
        let known_hosts = directory.path().join("known-hosts");

        let store = Arc::new(MemoryWorkspaceStore::default());
        let target = proxy_machine(
            "target",
            "10.0.1.3",
            22,
            "root",
            "ghost@missing.example:22",
            &pin('A'),
            0,
        );
        futures::executor::block_on(NodeRepository::insert(store.as_ref(), target.clone()))
            .unwrap();
        assert!(matches!(
            futures::executor::block_on(build_ssh_config_resolved(
                store.as_ref(),
                &target,
                &known_hosts,
            )),
            Err(TransportError::ProxyJumpMissing { .. })
        ));

        let ambiguous_store = Arc::new(MemoryWorkspaceStore::default());
        let first = proxy_machine("first", "10.0.1.8", 22, "alice", "", &pin('B'), 0);
        let second = proxy_machine("second", "10.0.1.8", 22, "bob", "", &pin('C'), 0);
        let target = proxy_machine(
            "target",
            "10.0.1.3",
            22,
            "root",
            "10.0.1.8:22",
            &pin('A'),
            0,
        );
        for machine in [&first, &second, &target] {
            futures::executor::block_on(NodeRepository::insert(
                ambiguous_store.as_ref(),
                machine.clone(),
            ))
            .unwrap();
        }
        assert!(matches!(
            futures::executor::block_on(build_ssh_config_resolved(
                ambiguous_store.as_ref(),
                &target,
                &known_hosts,
            )),
            Err(TransportError::ProxyJumpAmbiguous { .. })
        ));
        let mut exact_target = target.clone();
        exact_target.proxy_jump = orbit_domain::ProxyJump::parse("bob@10.0.1.8:22").unwrap();
        let exact = futures::executor::block_on(build_ssh_config_resolved(
            ambiguous_store.as_ref(),
            &exact_target,
            &known_hosts,
        ))
        .expect("user disambiguates jump");
        assert_eq!(exact.jump().expect("jump").endpoint.user(), "bob");

        let cycle_store = Arc::new(MemoryWorkspaceStore::default());
        let cycle_a = proxy_machine(
            "cycle-a",
            "10.0.2.1",
            22,
            "a",
            "b@10.0.2.2:22",
            &pin('D'),
            0,
        );
        let cycle_b = proxy_machine(
            "cycle-b",
            "10.0.2.2",
            22,
            "b",
            "a@10.0.2.1:22",
            &pin('E'),
            0,
        );
        for machine in [&cycle_a, &cycle_b] {
            futures::executor::block_on(NodeRepository::insert(
                cycle_store.as_ref(),
                machine.clone(),
            ))
            .unwrap();
        }
        assert!(matches!(
            futures::executor::block_on(build_ssh_config_resolved(
                cycle_store.as_ref(),
                &cycle_a,
                &known_hosts,
            )),
            Err(TransportError::ProxyJumpCycle { .. })
        ));

        let unpinned_store = Arc::new(MemoryWorkspaceStore::default());
        let unpinned = proxy_machine("unpinned", "10.0.3.1", 22, "jump", "", "", 0);
        let target = proxy_machine(
            "target",
            "10.0.3.2",
            22,
            "root",
            "jump@10.0.3.1:22",
            &pin('F'),
            0,
        );
        for machine in [&unpinned, &target] {
            futures::executor::block_on(NodeRepository::insert(
                unpinned_store.as_ref(),
                machine.clone(),
            ))
            .unwrap();
        }
        assert!(matches!(
            futures::executor::block_on(build_ssh_config_resolved(
                unpinned_store.as_ref(),
                &target,
                &known_hosts,
            )),
            Err(TransportError::HostKeyUnknown { host, port }) if host == "10.0.3.1" && port == 22
        ));
    }

    #[test]
    fn proxy_jump_hops_keep_independent_agent_and_interactive_auth() {
        let store = Arc::new(MemoryWorkspaceStore::default());
        let make_hop = |id: &str,
                        host: &str,
                        port: u16,
                        proxy_jump: &str,
                        method: &str,
                        password: &str,
                        fingerprint: char| {
            let mut machine = Machine::create(
                MachineId::parse(id).expect("id"),
                MachineInput {
                    name: Some(id.to_owned()),
                    host: Some(host.to_owned()),
                    port: Some(u32::from(port)),
                    user: Some("ops".to_owned()),
                    auth_method: Some(method.to_owned()),
                    auth_value: Some(SecretString::from(password)),
                    proxy_jump: Some(proxy_jump.to_owned()),
                    identities_only: (method == "agent").then_some(true),
                    ..MachineInput::default()
                },
                100,
            )
            .expect("hop machine");
            machine.host_key.fingerprint = pin(fingerprint);
            machine
        };
        let outer = make_hop("outer", "10.9.0.1", 22, "", "agent", "", 'A');
        let middle = make_hop(
            "middle",
            "10.9.0.2",
            2222,
            "ops@10.9.0.1:22",
            "mfa",
            "jump-fallback",
            'B',
        );
        let target = make_hop(
            "target",
            "10.9.0.3",
            2202,
            "ops@10.9.0.2:2222",
            "keyboard_interactive",
            "target-fallback",
            'C',
        );
        for machine in [&outer, &middle, &target] {
            futures::executor::block_on(NodeRepository::insert(store.as_ref(), machine.clone()))
                .unwrap();
        }
        let directory = tempfile::tempdir().unwrap();
        let known_hosts = directory.path().join("known-hosts");
        let config = futures::executor::block_on(build_ssh_config_resolved(
            store.as_ref(),
            &target,
            &known_hosts,
        ))
        .expect("resolved chain");
        let debug = format!("{config:?}");
        assert!(!debug.contains("jump-fallback"));
        assert!(!debug.contains("target-fallback"));

        let password_prompt = [KeyboardInteractivePrompt {
            prompt: "Password:".to_owned(),
            echo: false,
        }];
        let SshAuth::KeyboardInteractive { responder, .. } = &config.auth else {
            panic!("target interactive auth");
        };
        assert_eq!(
            futures::executor::block_on(responder.respond(&password_prompt)),
            Ok(vec!["target-fallback".to_owned()])
        );

        let middle_config = config.jump().expect("middle hop");
        let SshAuth::KeyboardInteractive { responder, .. } = &middle_config.auth else {
            panic!("middle interactive auth");
        };
        assert_eq!(
            futures::executor::block_on(responder.respond(&password_prompt)),
            Ok(vec!["jump-fallback".to_owned()])
        );

        let outer_config = middle_config.jump().expect("outer hop");
        assert!(matches!(outer_config.auth, SshAuth::Agent));
        assert!(outer_config.identities_only);
        assert!(!config.identities_only);
        assert!(!middle_config.identities_only);

        let (_interactive_config, auth_prompts) = futures::executor::block_on(
            build_terminal_ssh_config_resolved(store.as_ref(), &target, &known_hosts),
        )
        .expect("interactive terminal config");
        assert_eq!(
            _interactive_config.timeouts.handshake,
            INTERACTIVE_AUTH_HANDSHAKE_TIMEOUT
        );
        assert_eq!(
            _interactive_config
                .jump()
                .expect("middle")
                .timeouts
                .handshake,
            INTERACTIVE_AUTH_HANDSHAKE_TIMEOUT
        );
        assert_eq!(
            _interactive_config
                .jump()
                .and_then(|middle| middle.jump())
                .expect("outer")
                .timeouts
                .handshake,
            orbit_transport::SshTimeouts::default().handshake
        );
        assert!(auth_prompts.drain().is_empty());
    }
}

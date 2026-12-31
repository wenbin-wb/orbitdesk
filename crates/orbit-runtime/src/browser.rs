use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use orbit_core::ports::NodeRepository;
use orbit_domain::{AuthMethod, Machine, MachineId, MachineStatus};
use orbit_platform::browser_manager::{
    BrowserMachine, BrowserManager, BrowserManagerConfig, BrowserManagerError, MachineResolver,
};
use orbit_transport::{
    DirectTcpIpConnector, HostKeyPolicy, SocksConfig, SshAuth, SshConfig, SshConnection,
    SshConnectorFactory, SshEndpoint, SshTunnelProvider, TransportError, known_host_pin,
};
use tokio_util::sync::CancellationToken;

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
        let config = build_ssh_config(&machine, &self.known_hosts_file)?;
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
    let endpoint = SshEndpoint::new(&machine.host, machine.port, &machine.user)?;
    let auth = build_auth(machine)?;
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
    SshConfig::new(endpoint, auth, host_key)
}

fn build_auth(machine: &Machine) -> Result<SshAuth, TransportError> {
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
            Ok(SshAuth::private_key(pem, passphrase))
        }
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
    use orbit_transport::upsert_known_host_key;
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
}

use std::path::Path;
use std::time::Duration;

use orbit_domain::Machine;
use orbit_transport::{DirectTcpIpConnector, SshConnection};
use tokio_util::sync::CancellationToken;

use crate::browser::build_ssh_config;
use crate::error::RuntimeError;

const INVENTORY_SCRIPT: &str = r#"printf 'HOST=%s\n' "$(hostname 2>/dev/null || uname -n)"
printf 'OS=%s\n' "$(. /etc/os-release 2>/dev/null && printf '%s' "$PRETTY_NAME" || uname -s)"
printf 'KERNEL=%s\n' "$(uname -sr 2>/dev/null)"
printf 'ARCH=%s\n' "$(uname -m 2>/dev/null)"
printf 'CORES=%s\n' "$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null)"
printf 'UPTIME=%s\n' "$(cut -d. -f1 /proc/uptime 2>/dev/null)"
printf 'LOAD=%s\n' "$(cut -d' ' -f1-3 /proc/loadavg 2>/dev/null)"
printf 'MEMTOTAL=%s\n' "$(awk '/^MemTotal:/{print $2*1024}' /proc/meminfo 2>/dev/null)"
printf 'MEMAVAILABLE=%s\n' "$(awk '/^MemAvailable:/{print $2*1024}' /proc/meminfo 2>/dev/null)"
printf 'DISKTOTAL=%s\n' "$(df -B1 / 2>/dev/null | awk 'NR==2{print $2}')"
printf 'DISKUSED=%s\n' "$(df -B1 / 2>/dev/null | awk 'NR==2{print $3}')"
"#;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SystemInventory {
    pub hostname: String,
    pub os: String,
    pub kernel: String,
    pub arch: String,
    pub cpu_cores: Option<u32>,
    pub uptime_seconds: Option<u64>,
    pub load_average: Option<(f32, f32, f32)>,
    pub memory_total: Option<u64>,
    pub memory_available: Option<u64>,
    pub disk_total: Option<u64>,
    pub disk_used: Option<u64>,
}

impl SystemInventory {
    pub fn memory_used(&self) -> Option<u64> {
        let total = self.memory_total?;
        let available = self.memory_available?;
        Some(total.saturating_sub(available))
    }
}

pub(crate) async fn collect_inventory(
    machine: &Machine,
    known_hosts_file: &Path,
) -> Result<SystemInventory, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let output = match tokio::time::timeout(
        Duration::from_secs(15),
        connection.run_command(INVENTORY_SCRIPT, cancel.clone(), 64 * 1024),
    )
    .await
    {
        Ok(result) => result?,
        Err(_) => return Err(RuntimeError::InvalidArgument("系统盘点请求超时".to_owned())),
    };
    let _ = connection.close().await;
    if output.exit_status.is_some_and(|status| status != 0) && output.stdout.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(RuntimeError::InvalidArgument(format!(
            "系统盘点命令失败 (exit {:?}): {}",
            output.exit_status,
            stderr.trim()
        )));
    }
    Ok(parse_inventory(&String::from_utf8_lossy(&output.stdout)))
}

fn parse_inventory(stdout: &str) -> SystemInventory {
    let mut inventory = SystemInventory::default();
    for line in stdout.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "HOST" => inventory.hostname = value.to_owned(),
            "OS" => inventory.os = value.to_owned(),
            "KERNEL" => inventory.kernel = value.to_owned(),
            "ARCH" => inventory.arch = value.to_owned(),
            "CORES" => inventory.cpu_cores = value.parse().ok(),
            "UPTIME" => inventory.uptime_seconds = value.parse().ok(),
            "LOAD" => {
                let parts = value
                    .split_whitespace()
                    .filter_map(|part| part.parse::<f32>().ok())
                    .collect::<Vec<_>>();
                if parts.len() == 3 {
                    inventory.load_average = Some((parts[0], parts[1], parts[2]));
                }
            }
            "MEMTOTAL" => inventory.memory_total = value.parse().ok(),
            "MEMAVAILABLE" => inventory.memory_available = value.parse().ok(),
            "DISKTOTAL" => inventory.disk_total = value.parse().ok(),
            "DISKUSED" => inventory.disk_used = value.parse().ok(),
            _ => {}
        }
    }
    inventory
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::Arc;

    use orbit_domain::{MachineInput, SecretString};
    use rand::rngs::ThreadRng;
    use russh::keys::{Algorithm, PrivateKey};
    use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session};
    use russh::{Channel, ChannelId};
    use tokio::net::TcpListener;
    use tokio::task::JoinSet;

    use super::*;
    use crate::runtime::{NativeRuntime, RuntimePaths};

    const INVENTORY_OUTPUT: &str = "HOST=edge-node\nOS=Debian GNU/Linux 12\nKERNEL=Linux 6.1.0\nARCH=x86_64\nCORES=4\nUPTIME=86400\nLOAD=0.42 0.31 0.25\nMEMTOTAL=8589934592\nMEMAVAILABLE=4294967296\nDISKTOTAL=107374182400\nDISKUSED=42949672960\n";

    struct EmbeddedExecServer {
        address: SocketAddr,
        cancel: CancellationToken,
    }

    impl Drop for EmbeddedExecServer {
        fn drop(&mut self) {
            self.cancel.cancel();
        }
    }

    impl EmbeddedExecServer {
        async fn start(mut rng: ThreadRng) -> Self {
            let host_key = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("host key");
            let mut config = server::Config::default();
            config.keys = vec![host_key];
            config.auth_rejection_time = Duration::from_millis(10);
            config.auth_rejection_time_initial = Some(Duration::from_millis(10));
            config.inactivity_timeout = Some(Duration::from_secs(10));
            config.preferred = russh::Preferred {
                kex: std::borrow::Cow::Owned(vec![russh::kex::CURVE25519]),
                ..Default::default()
            };
            let config = Arc::new(config);
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind exec");
            let address = listener.local_addr().expect("exec addr");
            let cancel = CancellationToken::new();
            let shutdown = cancel.clone();
            tokio::spawn(async move {
                let mut tasks = JoinSet::new();
                loop {
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                        accepted = listener.accept() => match accepted {
                            Ok((socket, _)) => {
                                let config = Arc::clone(&config);
                                tasks.spawn(async move {
                                    let handler = ExecServerHandler;
                                    if let Ok((_handle, session)) =
                                        server::start_stream(config, socket, handler).await
                                    {
                                        let _ = session.await;
                                    }
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
                tasks.abort_all();
                while tasks.join_next().await.is_some() {}
            });
            Self { address, cancel }
        }
    }

    struct ExecServerHandler;

    impl server::Handler for ExecServerHandler {
        type Error = russh::Error;

        async fn auth_password(
            &mut self,
            _user: &str,
            _password: &str,
        ) -> Result<Auth, Self::Error> {
            Ok(Auth::Accept)
        }

        async fn channel_open_session(
            &mut self,
            _channel: Channel<Msg>,
            reply: ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            reply.accept().await;
            Ok(())
        }

        async fn exec_request(
            &mut self,
            channel: ChannelId,
            _data: &[u8],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            session.channel_success(channel)?;
            session.data(channel, INVENTORY_OUTPUT.as_bytes().to_vec())?;
            let _ = session.exit_status_request(channel, 0);
            session.close(channel)?;
            Ok(())
        }
    }

    #[test]
    fn collects_inventory_from_remote_exec_output() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("server runtime");
        let server = server_runtime.block_on(EmbeddedExecServer::start(rand::rng()));
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Exec Node".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("orbit".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("exec-password")),
                ..MachineInput::default()
            })
            .expect("create node");
        let node_id = node.id.to_string();
        let probe = runtime.probe_host_key_blocking(&node_id).expect("probe");
        runtime
            .trust_host_key_blocking(&node_id, &probe)
            .expect("trust");

        let inventory = runtime
            .system_inventory_blocking(&node_id)
            .expect("inventory");
        assert_eq!(inventory.hostname, "edge-node");
        assert_eq!(inventory.os, "Debian GNU/Linux 12");
        assert_eq!(inventory.kernel, "Linux 6.1.0");
        assert_eq!(inventory.arch, "x86_64");
        assert_eq!(inventory.cpu_cores, Some(4));
        assert_eq!(inventory.uptime_seconds, Some(86_400));
        assert_eq!(inventory.load_average, Some((0.42, 0.31, 0.25)));
        assert_eq!(inventory.memory_total, Some(8_589_934_592));
        assert_eq!(inventory.memory_used(), Some(4_294_967_296));
        assert_eq!(inventory.disk_total, Some(107_374_182_400));
        assert_eq!(inventory.disk_used, Some(42_949_672_960));
    }

    #[test]
    fn parses_partial_inventory_without_panicking() {
        let inventory = parse_inventory("HOST=only-host\nLOAD=bad\nMEMTOTAL=abc\n");
        assert_eq!(inventory.hostname, "only-host");
        assert_eq!(inventory.os, "");
        assert_eq!(inventory.load_average, None);
        assert_eq!(inventory.memory_total, None);

        let without_available = parse_inventory("MEMTOTAL=8589934592\n");
        assert_eq!(without_available.memory_total, Some(8_589_934_592));
        assert_eq!(without_available.memory_used(), None);
    }
}

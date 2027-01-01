use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use orbit_domain::Machine;
use orbit_transport::{
    DirectTcpIpConnector, SshConfig, SshConnection, TerminalEvent, TerminalSize,
};
use tokio::sync::mpsc as tokio_mpsc;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroize as _;

use crate::browser::{browser_runtime, build_ssh_config};
use crate::error::RuntimeError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalSessionEvent {
    Connected,
    Data(Vec<u8>),
    Exited(Option<u32>),
    Closed,
    Error(String),
}

enum ShellCommand {
    Input(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Close,
}

pub struct TerminalSession {
    commands: tokio_mpsc::Sender<ShellCommand>,
    events: mpsc::Receiver<TerminalSessionEvent>,
    closed: Arc<AtomicBool>,
    cancel: CancellationToken,
}

impl fmt::Debug for TerminalSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TerminalSession")
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

impl TerminalSession {
    pub fn send_input(&self, data: impl Into<Vec<u8>>) -> bool {
        if self.closed.load(Ordering::SeqCst) {
            return false;
        }
        self.commands
            .try_send(ShellCommand::Input(data.into()))
            .is_ok()
    }

    pub fn resize(&self, cols: u16, rows: u16) -> bool {
        if self.closed.load(Ordering::SeqCst) {
            return false;
        }
        self.commands
            .try_send(ShellCommand::Resize { cols, rows })
            .is_ok()
    }

    pub fn close(&self) {
        self.cancel.cancel();
        let _ = self.commands.try_send(ShellCommand::Close);
    }

    pub fn try_recv(&self) -> Option<TerminalSessionEvent> {
        self.events.try_recv().ok()
    }

    pub fn drain(&self) -> Vec<TerminalSessionEvent> {
        std::iter::from_fn(|| self.try_recv()).collect()
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.cancel.cancel();
        let _ = self.commands.try_send(ShellCommand::Close);
    }
}

pub(crate) fn start_terminal_session(
    machine: &Machine,
    known_hosts_file: &Path,
    cols: u16,
    rows: u16,
) -> Result<TerminalSession, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    let size = TerminalSize::new(cols, rows)?;
    let runtime = browser_runtime()?;
    let (command_tx, mut command_rx) = tokio_mpsc::channel(256);
    let (event_tx, event_rx) = mpsc::channel();
    let closed = Arc::new(AtomicBool::new(false));
    let task_closed = Arc::clone(&closed);
    let cancel = CancellationToken::new();
    let task_cancel = cancel.clone();
    runtime.spawn(async move {
        if let Err(error) = run_shell(config, size, &mut command_rx, &event_tx, task_cancel).await {
            let _ = event_tx.send(TerminalSessionEvent::Error(format!(
                "{}: {error}",
                error.code()
            )));
        }
        let _ = event_tx.send(TerminalSessionEvent::Closed);
        task_closed.store(true, Ordering::SeqCst);
    });
    Ok(TerminalSession {
        commands: command_tx,
        events: event_rx,
        closed,
        cancel,
    })
}

async fn run_shell(
    config: SshConfig,
    size: TerminalSize,
    commands: &mut tokio_mpsc::Receiver<ShellCommand>,
    events: &mpsc::Sender<TerminalSessionEvent>,
    cancel: CancellationToken,
) -> Result<(), orbit_transport::TransportError> {
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let mut shell = connection.open_shell(size, cancel.clone()).await?;
    if events.send(TerminalSessionEvent::Connected).is_err() {
        let _ = shell.close().await;
        let _ = connection.close().await;
        return Ok(());
    }
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            command = commands.recv() => match command {
                Some(ShellCommand::Input(mut data)) => {
                    let result = shell.send_input(&data).await;
                    data.zeroize();
                    result?;
                }
                Some(ShellCommand::Resize { cols, rows }) => {
                    if let Ok(new_size) = TerminalSize::new(cols, rows) {
                        shell.resize(new_size).await?;
                    }
                }
                Some(ShellCommand::Close) | None => break,
            },
            event = shell.next_event() => match event {
                Some(TerminalEvent::Data(data)) => {
                    if events.send(TerminalSessionEvent::Data(data)).is_err() {
                        break;
                    }
                }
                Some(TerminalEvent::ExtendedData { data, .. }) => {
                    if events.send(TerminalSessionEvent::Data(data)).is_err() {
                        break;
                    }
                }
                Some(TerminalEvent::ExitStatus(code)) => {
                    let _ = events.send(TerminalSessionEvent::Exited(Some(code)));
                }
                Some(TerminalEvent::Closed) | None => break,
            },
        }
    }
    let _ = shell.close().await;
    let _ = connection.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use orbit_domain::{MachineInput, SecretString};
    use orbit_transport::host_key_fingerprint;
    use rand::rngs::ThreadRng;
    use russh::keys::{Algorithm, PrivateKey};
    use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session};
    use russh::{Channel, ChannelId};
    use tokio::net::TcpListener;
    use tokio::task::JoinSet;

    use super::*;
    use crate::runtime::{NativeRuntime, RuntimePaths};

    struct EmbeddedSshServer {
        address: SocketAddr,
        pty_size: Arc<Mutex<Option<(u32, u32)>>>,
        cancel: CancellationToken,
    }

    impl Drop for EmbeddedSshServer {
        fn drop(&mut self) {
            self.cancel.cancel();
        }
    }

    impl EmbeddedSshServer {
        async fn start(password: &str, mut rng: ThreadRng) -> Self {
            let host_key = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("host key");
            let _fingerprint = host_key_fingerprint(host_key.public_key());
            let mut config = server::Config::default();
            config.keys = vec![host_key];
            config.auth_rejection_time = Duration::from_millis(10);
            config.auth_rejection_time_initial = Some(Duration::from_millis(10));
            config.inactivity_timeout = Some(Duration::from_secs(30));
            config.preferred = russh::Preferred {
                kex: std::borrow::Cow::Owned(vec![russh::kex::CURVE25519]),
                ..Default::default()
            };
            let config = Arc::new(config);
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ssh");
            let address = listener.local_addr().expect("ssh addr");
            let cancel = CancellationToken::new();
            let shutdown = cancel.clone();
            let password = Arc::<str>::from(password);
            let pty_size = Arc::new(Mutex::new(None));
            let server_pty = Arc::clone(&pty_size);
            tokio::spawn(async move {
                let mut tasks = JoinSet::new();
                loop {
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                        accepted = listener.accept() => match accepted {
                            Ok((socket, _)) => {
                                let config = Arc::clone(&config);
                                let password = Arc::clone(&password);
                                let pty_size = Arc::clone(&server_pty);
                                tasks.spawn(async move {
                                    let handler = ShellServerHandler { password, pty_size };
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
            Self {
                address,
                pty_size,
                cancel,
            }
        }
    }

    struct ShellServerHandler {
        password: Arc<str>,
        pty_size: Arc<Mutex<Option<(u32, u32)>>>,
    }

    impl server::Handler for ShellServerHandler {
        type Error = russh::Error;

        async fn auth_password(
            &mut self,
            _user: &str,
            password: &str,
        ) -> Result<Auth, Self::Error> {
            if password == self.password.as_ref() {
                Ok(Auth::Accept)
            } else {
                Ok(Auth::reject())
            }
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

        async fn pty_request(
            &mut self,
            channel: ChannelId,
            _term: &str,
            col_width: u32,
            row_height: u32,
            _pix_width: u32,
            _pix_height: u32,
            _modes: &[(russh::Pty, u32)],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            if let Ok(mut size) = self.pty_size.lock() {
                *size = Some((col_width, row_height));
            }
            session.channel_success(channel)?;
            Ok(())
        }

        async fn shell_request(
            &mut self,
            channel: ChannelId,
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            session.channel_success(channel)?;
            Ok(())
        }

        async fn data(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            if data == b"exit\r" || data == b"exit\n" {
                let _ = session.exit_status_request(channel, 0);
                session.close(channel)?;
                return Ok(());
            }
            session.data(channel, data.to_vec())?;
            Ok(())
        }
    }

    fn wait_for_event(
        session: &TerminalSession,
        timeout: Duration,
        mut predicate: impl FnMut(&TerminalSessionEvent) -> bool,
    ) -> bool {
        let started = Instant::now();
        while started.elapsed() < timeout {
            for event in session.drain() {
                if predicate(&event) {
                    return true;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    fn wait_for_output(session: &TerminalSession, needle: &str, timeout: Duration) -> bool {
        let mut output = Vec::new();
        let started = Instant::now();
        while started.elapsed() < timeout {
            for event in session.drain() {
                if let TerminalSessionEvent::Data(data) = event {
                    output.extend_from_slice(&data);
                    if String::from_utf8_lossy(&output).contains(needle) {
                        return true;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    fn runtime_with_shell_node(
        server: &EmbeddedSshServer,
        dir: &std::path::Path,
    ) -> (NativeRuntime, String) {
        let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(dir)).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Embedded Shell".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("orbit".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("shell-password")),
                ..MachineInput::default()
            })
            .expect("create node");
        (runtime, node.id.to_string())
    }

    #[test]
    fn interactive_shell_connects_pumps_input_output_and_closes() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("server runtime");
        let server =
            server_runtime.block_on(EmbeddedSshServer::start("shell-password", rand::rng()));
        let temp = tempfile::tempdir().expect("tempdir");
        let (runtime, node_id) = runtime_with_shell_node(&server, temp.path());

        let before_trust = runtime.open_terminal_blocking(&node_id, 80, 24);
        let error = before_trust.expect_err("host key must be pinned before opening a shell");
        assert_eq!(error.code(), "SSH_HOST_KEY_UNKNOWN");

        let probe = runtime.probe_host_key_blocking(&node_id).expect("probe");
        runtime
            .trust_host_key_blocking(&node_id, &probe)
            .expect("trust host key");

        let session = runtime
            .open_terminal_blocking(&node_id, 80, 24)
            .expect("open terminal");
        assert!(
            wait_for_event(&session, Duration::from_secs(10), |event| {
                matches!(event, TerminalSessionEvent::Connected)
            }),
            "shell did not connect in time"
        );
        assert_eq!(*server.pty_size.lock().expect("pty size"), Some((80, 24)));

        assert!(session.send_input(b"echo hello\r".to_vec()));
        assert!(
            wait_for_output(&session, "echo hello", Duration::from_secs(5)),
            "shell did not echo typed input"
        );
        assert!(session.resize(100, 30));
        assert!(session.send_input(b"exit\r".to_vec()));
        assert!(
            wait_for_event(&session, Duration::from_secs(10), |event| {
                matches!(event, TerminalSessionEvent::Exited(Some(0)))
            }),
            "shell did not report exit status"
        );
        let closed_deadline = Instant::now() + Duration::from_secs(5);
        while !session.is_closed() && Instant::now() < closed_deadline {
            let _ = session.drain();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(session.is_closed());
    }
}

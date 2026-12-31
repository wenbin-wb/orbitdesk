use std::collections::HashMap;
use std::future::pending;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{broadcast, watch};
use tokio::time::{sleep, timeout};

use super::*;

struct FakeResolver {
    machines: Mutex<HashMap<String, BrowserMachine>>,
    locked: AtomicBool,
}

impl FakeResolver {
    fn new(machines: &[BrowserMachine]) -> Self {
        Self {
            machines: Mutex::new(
                machines
                    .iter()
                    .map(|machine| (machine.id.clone(), machine.clone()))
                    .collect(),
            ),
            locked: AtomicBool::new(false),
        }
    }

    fn machine(id: &str) -> BrowserMachine {
        BrowserMachine {
            id: id.to_owned(),
            name: format!("Node {id}"),
            online: true,
        }
    }

    fn set_locked(&self, locked: bool) {
        self.locked.store(locked, Ordering::SeqCst);
    }
}

#[async_trait]
impl MachineResolver for FakeResolver {
    async fn resolve(
        &self,
        machine_id: &str,
    ) -> Result<Option<BrowserMachine>, BrowserManagerError> {
        if self.locked.load(Ordering::SeqCst) {
            return Err(BrowserManagerError::WorkspaceLocked);
        }
        Ok(self.machines.lock().unwrap().get(machine_id).cloned())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OpenedTunnel {
    machine_id: String,
    tunnel_id: String,
    port: u16,
}

struct FakeTunnel {
    events: broadcast::Sender<TunnelStateEvent>,
    attempts: AtomicUsize,
    opened: Mutex<Vec<OpenedTunnel>>,
    closed: Mutex<Vec<String>>,
    fail: Mutex<Option<String>>,
    block_open: AtomicBool,
    next_port: AtomicU16,
}

impl FakeTunnel {
    fn new() -> Self {
        let (events, _) = broadcast::channel(16);
        Self {
            events,
            attempts: AtomicUsize::new(0),
            opened: Mutex::new(Vec::new()),
            closed: Mutex::new(Vec::new()),
            fail: Mutex::new(None),
            block_open: AtomicBool::new(false),
            next_port: AtomicU16::new(41_000),
        }
    }

    fn set_failure(&self, message: &str) {
        *self.fail.lock().unwrap() = Some(message.to_owned());
    }

    fn set_block_open(&self, blocked: bool) {
        self.block_open.store(blocked, Ordering::SeqCst);
    }

    fn attempts(&self) -> usize {
        self.attempts.load(Ordering::SeqCst)
    }

    fn opened(&self) -> Vec<OpenedTunnel> {
        self.opened.lock().unwrap().clone()
    }

    fn closed(&self) -> Vec<String> {
        self.closed.lock().unwrap().clone()
    }

    fn emit(&self, tunnel_id: &str, status: &str, error: &str) {
        let _ = self.events.send(TunnelStateEvent {
            tunnel_id: tunnel_id.to_owned(),
            status: status.to_owned(),
            error: error.to_owned(),
        });
    }
}

#[async_trait]
impl TunnelProvider for FakeTunnel {
    async fn open_socks(&self, machine: &BrowserMachine, tunnel_id: &str) -> Result<u16, String> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        if self.block_open.load(Ordering::SeqCst) {
            pending::<()>().await;
        }
        if let Some(message) = self.fail.lock().unwrap().clone() {
            return Err(message);
        }
        let port = self.next_port.fetch_add(1, Ordering::SeqCst);
        self.opened.lock().unwrap().push(OpenedTunnel {
            machine_id: machine.id.clone(),
            tunnel_id: tunnel_id.to_owned(),
            port,
        });
        Ok(port)
    }

    async fn close(&self, tunnel_id: &str) -> Result<(), String> {
        self.closed.lock().unwrap().push(tunnel_id.to_owned());
        Ok(())
    }

    fn subscribe(&self) -> Option<broadcast::Receiver<TunnelStateEvent>> {
        Some(self.events.subscribe())
    }
}

struct FakeChildState {
    pid: u32,
    exited: watch::Sender<Option<BrowserExit>>,
    signals: Mutex<Vec<&'static str>>,
    ignore_terminate: bool,
}

#[derive(Clone)]
struct FakeChildHandle {
    state: Arc<FakeChildState>,
}

impl FakeChildHandle {
    fn exit_now(&self, code: Option<i32>) {
        self.state
            .exited
            .send_replace(Some(BrowserExit::exited(code)));
    }

    fn fail_now(&self, error: &str) {
        self.state
            .exited
            .send_replace(Some(BrowserExit::failed(error)));
    }

    fn signals(&self) -> Vec<&'static str> {
        self.state.signals.lock().unwrap().clone()
    }
}

#[async_trait]
impl BrowserChild for FakeChildHandle {
    fn pid(&self) -> u32 {
        self.state.pid
    }

    async fn wait(&self) -> BrowserExit {
        let mut receiver = self.state.exited.subscribe();
        match receiver.wait_for(Option::is_some).await {
            Ok(value) => value
                .as_ref()
                .cloned()
                .unwrap_or_else(|| BrowserExit::failed("fake exit unavailable")),
            Err(error) => BrowserExit::failed(error.to_string()),
        }
    }

    fn request_terminate(&self) {
        self.state.signals.lock().unwrap().push("SIGTERM");
        if !self.state.ignore_terminate {
            self.exit_now(Some(0));
        }
    }

    fn force_terminate(&self) {
        self.state.signals.lock().unwrap().push("SIGKILL");
        self.exit_now(Some(137));
    }
}

#[derive(Clone, Default)]
struct LaunchRecord {
    executable: PathBuf,
    arguments: Vec<String>,
    child: Option<FakeChildHandle>,
}

#[derive(Clone, Default)]
struct LauncherConfig {
    fail: Option<String>,
    hang: bool,
    early_exit: Option<i32>,
    ignore_terminate: bool,
}

struct FakeLauncher {
    config: LauncherConfig,
    records: Mutex<Vec<LaunchRecord>>,
    next_pid: AtomicU32,
}

impl FakeLauncher {
    fn new() -> Self {
        Self {
            config: LauncherConfig::default(),
            records: Mutex::new(Vec::new()),
            next_pid: AtomicU32::new(5000),
        }
    }

    fn with_config(config: LauncherConfig) -> Self {
        Self {
            config,
            ..Self::new()
        }
    }

    fn records(&self) -> Vec<LaunchRecord> {
        self.records.lock().unwrap().clone()
    }
}

#[async_trait]
impl ProcessLauncher for FakeLauncher {
    async fn launch(
        &self,
        executable: &Path,
        arguments: &[String],
    ) -> Result<Box<dyn BrowserChild>, String> {
        if self.config.hang {
            pending::<()>().await;
        }
        if let Some(failure) = &self.config.fail {
            return Err(failure.clone());
        }
        let pid = self.next_pid.fetch_add(1, Ordering::SeqCst);
        let (exited, _) = watch::channel(None);
        let handle = FakeChildHandle {
            state: Arc::new(FakeChildState {
                pid,
                exited,
                signals: Mutex::new(Vec::new()),
                ignore_terminate: self.config.ignore_terminate,
            }),
        };
        if let Some(code) = self.config.early_exit {
            handle.exit_now(Some(code));
        }
        self.records.lock().unwrap().push(LaunchRecord {
            executable: executable.to_path_buf(),
            arguments: arguments.to_vec(),
            child: Some(handle.clone()),
        });
        Ok(Box::new(handle))
    }
}

fn candidate() -> BrowserCandidate {
    BrowserCandidate {
        id: "chrome".to_owned(),
        name: "Google Chrome".to_owned(),
        executable: PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
    }
}

fn test_config(root: &Path) -> BrowserManagerConfig {
    let mut config = BrowserManagerConfig::new(root);
    config.max_browsers = 4;
    config.tunnel_timeout = Duration::from_millis(80);
    config.spawn_timeout = Duration::from_millis(80);
    config.early_exit_window = Duration::from_millis(8);
    config.terminate_timeout = Duration::from_millis(40);
    config.close_all_timeout = Duration::from_millis(600);
    config
}

fn build_manager(
    config: BrowserManagerConfig,
    resolver: Arc<FakeResolver>,
    tunnel: Arc<FakeTunnel>,
    launcher: Arc<FakeLauncher>,
    events: Arc<Mutex<Vec<BrowserEvent>>>,
) -> BrowserManager {
    let event_sink = Arc::clone(&events);
    BrowserManager::with_dependencies(
        config,
        BrowserManagerDependencies {
            tunnel,
            resolver,
            launcher: Some(launcher),
            browser_finder: Some(Arc::new(|| Some(candidate()))),
            event_handler: Some(Arc::new(move |event| {
                event_sink.lock().unwrap().push(event);
            })),
        },
    )
}

async fn wait_until(mut condition: impl FnMut() -> bool) {
    timeout(Duration::from_secs(2), async {
        loop {
            if condition() {
                return;
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("condition timed out");
}

#[tokio::test]
async fn open_launches_with_isolated_profile_and_socks_arguments_and_reuses_node() {
    let root = tempfile::tempdir().unwrap();
    let resolver = Arc::new(FakeResolver::new(&[FakeResolver::machine("machine-1")]));
    let tunnel = Arc::new(FakeTunnel::new());
    let launcher = Arc::new(FakeLauncher::new());
    let events = Arc::new(Mutex::new(Vec::new()));
    let manager = build_manager(
        test_config(root.path()),
        Arc::clone(&resolver),
        Arc::clone(&tunnel),
        Arc::clone(&launcher),
        Arc::clone(&events),
    );

    assert_eq!(
        manager.info(),
        BrowserInfo {
            available: true,
            browser: Some(BrowserSummary {
                id: "chrome".to_owned(),
                name: "Google Chrome".to_owned(),
            }),
        }
    );

    let first = manager
        .open("machine-1", "127.0.0.1:8080")
        .await
        .expect("open");
    assert_eq!(first.mode, "external");
    assert!(!first.reused);
    assert_eq!(first.browser_name, "Google Chrome");
    assert_eq!(first.proxy_port, 41_000);

    let records = launcher.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].executable, candidate().executable);
    let joined = records[0].arguments.join(" ");
    assert!(joined.contains("--proxy-server=socks5://127.0.0.1:41000"));
    assert!(joined.contains("--proxy-bypass-list=<-loopback>"));
    assert!(joined.contains("--disable-quic"));
    assert_eq!(
        records[0].arguments.last().map(String::as_str),
        Some("http://127.0.0.1:8080/")
    );
    let profile = records[0]
        .arguments
        .iter()
        .find_map(|argument| argument.strip_prefix("--user-data-dir="))
        .expect("profile argument");
    assert!(Path::new(profile).is_dir());
    assert_eq!(
        Path::new(profile),
        crate::browser::profile_directory_for(root.path(), "machine-1").unwrap()
    );
    assert_eq!(
        tunnel.opened(),
        vec![OpenedTunnel {
            machine_id: "machine-1".to_owned(),
            tunnel_id: "external-browser:machine-1".to_owned(),
            port: 41_000,
        }]
    );

    let reused = manager.open("machine-1", "").await.expect("reuse");
    assert!(reused.reused);
    assert_eq!(launcher.records().len(), 1);
    assert_eq!(tunnel.attempts(), 1);
    assert_eq!(
        manager.list(),
        vec![BrowserProcessInfo {
            machine_id: "machine-1".to_owned(),
            name: "Node machine-1".to_owned(),
            mode: "external".to_owned(),
            browser_id: "chrome".to_owned(),
            browser_name: "Google Chrome".to_owned(),
            proxy_port: 41_000,
            tunnel_state: "running".to_owned(),
            tunnel_error: String::new(),
        }]
    );

    assert!(manager.close_machine("machine-1").await);
    manager.remove_profile("machine-1").unwrap();
    assert!(!Path::new(profile).exists());
    assert!(!manager.close_machine("missing").await);
    manager.close_all().await;
}

#[tokio::test]
async fn concurrent_opens_for_same_machine_are_deduplicated() {
    let root = tempfile::tempdir().unwrap();
    let resolver = Arc::new(FakeResolver::new(&[FakeResolver::machine("machine-1")]));
    let tunnel = Arc::new(FakeTunnel::new());
    let launcher = Arc::new(FakeLauncher::new());
    let events = Arc::new(Mutex::new(Vec::new()));
    let manager = build_manager(
        test_config(root.path()),
        resolver,
        Arc::clone(&tunnel),
        Arc::clone(&launcher),
        events,
    );

    let (first, second) =
        tokio::join!(manager.open("machine-1", ""), manager.open("machine-1", ""));
    assert!(first.is_ok());
    assert!(second.is_ok());
    assert_eq!(launcher.records().len(), 1);
    assert_eq!(tunnel.attempts(), 1);
    assert_eq!(manager.list().len(), 1);
    manager.close_all().await;
}

#[tokio::test]
async fn oldest_browser_is_pruned_when_capacity_is_reached() {
    let root = tempfile::tempdir().unwrap();
    let resolver = Arc::new(FakeResolver::new(&[
        FakeResolver::machine("machine-1"),
        FakeResolver::machine("machine-2"),
        FakeResolver::machine("machine-3"),
    ]));
    let tunnel = Arc::new(FakeTunnel::new());
    let launcher = Arc::new(FakeLauncher::new());
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut config = test_config(root.path());
    config.max_browsers = 2;
    let manager = build_manager(
        config,
        resolver,
        Arc::clone(&tunnel),
        Arc::clone(&launcher),
        events,
    );

    manager.open("machine-1", "").await.unwrap();
    manager.open("machine-2", "").await.unwrap();
    manager.open("machine-3", "").await.unwrap();

    let ids = manager
        .list()
        .into_iter()
        .map(|item| item.machine_id)
        .collect::<Vec<_>>();
    assert_eq!(ids, vec!["machine-2", "machine-3"]);
    assert_eq!(launcher.records().len(), 3);
    assert!(
        launcher.records()[0]
            .child
            .as_ref()
            .unwrap()
            .signals()
            .contains(&"SIGTERM")
    );
    assert!(
        tunnel
            .closed()
            .contains(&"external-browser:machine-1".to_owned())
    );
    manager.close_all().await;
}

#[tokio::test]
async fn invalid_inputs_locked_or_missing_machine_and_missing_browser_never_fallback_to_direct() {
    let root = tempfile::tempdir().unwrap();
    let resolver = Arc::new(FakeResolver::new(&[BrowserMachine {
        id: "offline".to_owned(),
        name: "Offline".to_owned(),
        online: false,
    }]));
    let tunnel = Arc::new(FakeTunnel::new());
    let launcher = Arc::new(FakeLauncher::new());
    let events = Arc::new(Mutex::new(Vec::new()));
    let manager = build_manager(
        test_config(root.path()),
        Arc::clone(&resolver),
        Arc::clone(&tunnel),
        Arc::clone(&launcher),
        Arc::clone(&events),
    );

    assert_eq!(
        manager.open("", "").await.unwrap_err().code(),
        "INVALID_ARGUMENT"
    );
    assert_eq!(
        manager
            .open("missing", "javascript:alert(1)")
            .await
            .unwrap_err()
            .code(),
        "INVALID_ARGUMENT"
    );
    assert_eq!(
        manager.open("missing", "").await.unwrap_err().code(),
        "MACHINE_NOT_FOUND"
    );
    assert_eq!(
        manager.open("offline", "").await.unwrap_err().code(),
        "MACHINE_OFFLINE"
    );

    resolver.set_locked(true);
    assert_eq!(
        manager.open("offline", "").await.unwrap_err().code(),
        "WORKSPACE_LOCKED"
    );
    resolver.set_locked(false);

    let no_browser = BrowserManager::with_dependencies(
        test_config(root.path()),
        BrowserManagerDependencies {
            tunnel: tunnel.clone(),
            resolver: resolver.clone(),
            launcher: Some(launcher.clone()),
            browser_finder: Some(Arc::new(|| None)),
            event_handler: None,
        },
    );
    assert!(!no_browser.info().available);
    assert_eq!(
        no_browser.open("missing", "").await.unwrap_err().code(),
        "CHROME_NOT_FOUND"
    );
    assert_eq!(tunnel.attempts(), 0);
    assert!(launcher.records().is_empty());
}

#[tokio::test]
async fn tunnel_spawn_and_timeout_failures_close_resources_without_direct_launch() {
    let root = tempfile::tempdir().unwrap();
    let resolver = Arc::new(FakeResolver::new(&[FakeResolver::machine("machine-1")]));

    let tunnel = Arc::new(FakeTunnel::new());
    tunnel.set_failure("ssh down");
    let launcher = Arc::new(FakeLauncher::new());
    let manager = build_manager(
        test_config(root.path()),
        Arc::clone(&resolver),
        Arc::clone(&tunnel),
        Arc::clone(&launcher),
        Arc::new(Mutex::new(Vec::new())),
    );
    let error = manager.open("machine-1", "").await.unwrap_err();
    assert_eq!(error.code(), "TUNNEL_FAILED");
    assert!(error.to_string().contains("ssh down"));
    assert!(launcher.records().is_empty());
    manager.close_all().await;

    let tunnel = Arc::new(FakeTunnel::new());
    let failing = Arc::new(FakeLauncher::with_config(LauncherConfig {
        fail: Some("permission denied".to_owned()),
        ..LauncherConfig::default()
    }));
    let manager = build_manager(
        test_config(root.path()),
        Arc::clone(&resolver),
        Arc::clone(&tunnel),
        Arc::clone(&failing),
        Arc::new(Mutex::new(Vec::new())),
    );
    let error = manager.open("machine-1", "").await.unwrap_err();
    assert_eq!(error.code(), "CHROME_SPAWN_FAILED");
    assert!(error.to_string().contains("permission denied"));
    assert!(
        tunnel
            .closed()
            .contains(&"external-browser:machine-1".to_owned())
    );
    assert!(manager.list().is_empty());
    manager.close_all().await;

    let tunnel = Arc::new(FakeTunnel::new());
    let hanging = Arc::new(FakeLauncher::with_config(LauncherConfig {
        hang: true,
        ..LauncherConfig::default()
    }));
    let mut config = test_config(root.path());
    config.spawn_timeout = Duration::from_millis(15);
    let manager = build_manager(
        config,
        resolver,
        Arc::clone(&tunnel),
        Arc::clone(&hanging),
        Arc::new(Mutex::new(Vec::new())),
    );
    let error = manager.open("machine-1", "").await.unwrap_err();
    assert_eq!(error.code(), "CHROME_SPAWN_FAILED");
    assert!(error.to_string().contains("超时"));
    assert!(
        tunnel
            .closed()
            .contains(&"external-browser:machine-1".to_owned())
    );
    assert!(manager.list().is_empty());
    manager.close_all().await;
}

#[tokio::test]
async fn immediate_child_exit_is_reported_as_spawn_failure() {
    let root = tempfile::tempdir().unwrap();
    let resolver = Arc::new(FakeResolver::new(&[FakeResolver::machine("machine-1")]));
    let tunnel = Arc::new(FakeTunnel::new());
    let launcher = Arc::new(FakeLauncher::with_config(LauncherConfig {
        early_exit: Some(7),
        ..LauncherConfig::default()
    }));
    let manager = build_manager(
        test_config(root.path()),
        resolver,
        Arc::clone(&tunnel),
        launcher,
        Arc::new(Mutex::new(Vec::new())),
    );

    let error = manager.open("machine-1", "").await.unwrap_err();
    assert_eq!(error.code(), "CHROME_SPAWN_FAILED");
    assert!(error.to_string().contains("退出码 7"));
    assert!(
        tunnel
            .closed()
            .contains(&"external-browser:machine-1".to_owned())
    );
    assert!(manager.list().is_empty());
    manager.close_all().await;
}

#[tokio::test]
async fn child_exit_cleans_tunnel_and_emits_closed_or_error_event() {
    let root = tempfile::tempdir().unwrap();
    let resolver = Arc::new(FakeResolver::new(&[
        FakeResolver::machine("machine-1"),
        FakeResolver::machine("machine-2"),
    ]));
    let tunnel = Arc::new(FakeTunnel::new());
    let launcher = Arc::new(FakeLauncher::new());
    let events = Arc::new(Mutex::new(Vec::new()));
    let manager = build_manager(
        test_config(root.path()),
        resolver,
        Arc::clone(&tunnel),
        Arc::clone(&launcher),
        Arc::clone(&events),
    );

    manager.open("machine-1", "").await.unwrap();
    launcher.records()[0]
        .child
        .as_ref()
        .unwrap()
        .exit_now(Some(0));
    wait_until(|| {
        manager.list().is_empty()
            && events
                .lock()
                .unwrap()
                .iter()
                .any(|event| event.kind == BrowserEventKind::Closed)
    })
    .await;
    let closed = events
        .lock()
        .unwrap()
        .iter()
        .find(|event| event.kind == BrowserEventKind::Closed)
        .cloned()
        .unwrap();
    assert_eq!(closed.machine_id, "machine-1");
    assert_eq!(closed.reason, "chrome-exited");
    assert_eq!(closed.exit_code, Some(0));
    assert!(
        tunnel
            .closed()
            .contains(&"external-browser:machine-1".to_owned())
    );

    manager.open("machine-2", "").await.unwrap();
    launcher.records()[1]
        .child
        .as_ref()
        .unwrap()
        .fail_now("wait failed");
    wait_until(|| {
        events
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.kind == BrowserEventKind::SpawnError)
    })
    .await;
    let error_event = events
        .lock()
        .unwrap()
        .iter()
        .find(|event| event.kind == BrowserEventKind::SpawnError)
        .cloned()
        .unwrap();
    assert_eq!(error_event.reason, "chrome-error");
    assert_eq!(error_event.error, "wait failed");
    manager.close_all().await;
}

#[tokio::test]
async fn tunnel_failure_terminates_browser_and_emits_only_tunnel_error() {
    let root = tempfile::tempdir().unwrap();
    let resolver = Arc::new(FakeResolver::new(&[FakeResolver::machine("machine-9")]));
    let tunnel = Arc::new(FakeTunnel::new());
    let launcher = Arc::new(FakeLauncher::new());
    let events = Arc::new(Mutex::new(Vec::new()));
    let manager = build_manager(
        test_config(root.path()),
        resolver,
        Arc::clone(&tunnel),
        Arc::clone(&launcher),
        Arc::clone(&events),
    );

    manager.open("machine-9", "").await.unwrap();
    tunnel.emit("external-browser:machine-9", "error", "ssh disconnected");
    wait_until(|| {
        events
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.kind == BrowserEventKind::TunnelError)
            && manager.list().is_empty()
    })
    .await;

    let recorded = events.lock().unwrap().clone();
    assert!(recorded.iter().any(|event| {
        event.kind == BrowserEventKind::TunnelError
            && event.machine_id == "machine-9"
            && event.error == "ssh disconnected"
    }));
    assert!(
        !recorded
            .iter()
            .any(|event| event.kind == BrowserEventKind::Closed)
    );
    assert!(
        launcher.records()[0]
            .child
            .as_ref()
            .unwrap()
            .signals()
            .contains(&"SIGTERM")
    );
    assert!(
        tunnel
            .closed()
            .contains(&"external-browser:machine-9".to_owned())
    );
    manager.close_all().await;
}

#[tokio::test]
async fn close_machine_cancels_pending_open_and_closes_tunnel() {
    let root = tempfile::tempdir().unwrap();
    let resolver = Arc::new(FakeResolver::new(&[FakeResolver::machine("machine-1")]));
    let tunnel = Arc::new(FakeTunnel::new());
    tunnel.set_block_open(true);
    let launcher = Arc::new(FakeLauncher::new());
    let manager = build_manager(
        test_config(root.path()),
        resolver,
        Arc::clone(&tunnel),
        Arc::clone(&launcher),
        Arc::new(Mutex::new(Vec::new())),
    );

    let opening = {
        let manager = manager.clone();
        tokio::spawn(async move { manager.open("machine-1", "").await })
    };
    wait_until(|| tunnel.attempts() == 1).await;
    assert!(
        timeout(
            Duration::from_millis(500),
            manager.close_machine("machine-1")
        )
        .await
        .unwrap()
    );
    assert_eq!(opening.await.unwrap().unwrap_err().code(), "CHROME_ABORTED");
    assert!(launcher.records().is_empty());
    assert!(
        tunnel
            .closed()
            .contains(&"external-browser:machine-1".to_owned())
    );
    assert!(manager.list().is_empty());
    manager.close_all().await;
}

#[tokio::test]
async fn close_all_cancels_pending_opens_forces_ignored_termination_and_closes_new_opens() {
    let root = tempfile::tempdir().unwrap();
    let resolver = Arc::new(FakeResolver::new(&[FakeResolver::machine("pending")]));
    let blocker = Arc::new(FakeTunnel::new());
    blocker.set_block_open(true);
    let launcher = Arc::new(FakeLauncher::with_config(LauncherConfig {
        ignore_terminate: true,
        ..LauncherConfig::default()
    }));
    let mut config = test_config(root.path());
    config.max_browsers = 4;
    config.terminate_timeout = Duration::from_millis(20);
    config.close_all_timeout = Duration::from_millis(800);
    let manager = build_manager(
        config,
        resolver,
        Arc::clone(&blocker),
        Arc::clone(&launcher),
        Arc::new(Mutex::new(Vec::new())),
    );

    let pending_open = {
        let manager = manager.clone();
        tokio::spawn(async move { manager.open("pending", "").await })
    };
    wait_until(|| blocker.attempts() == 1).await;
    assert!(manager.close_all().await);
    assert_eq!(
        pending_open.await.unwrap().unwrap_err().code(),
        "CHROME_ABORTED"
    );
    assert_eq!(
        manager.open("pending", "").await.unwrap_err().code(),
        "CHROME_ABORTED"
    );

    let stubborn_tunnel = Arc::new(FakeTunnel::new());
    let stubborn_manager = build_manager(
        test_config(root.path()),
        Arc::new(FakeResolver::new(&[FakeResolver::machine("stubborn")])),
        Arc::clone(&stubborn_tunnel),
        Arc::clone(&launcher),
        Arc::new(Mutex::new(Vec::new())),
    );
    stubborn_manager.open("stubborn", "").await.unwrap();
    let stubborn_child = launcher.records()[0].child.as_ref().unwrap().clone();
    assert!(stubborn_manager.close_all().await);
    assert!(stubborn_child.signals().contains(&"SIGTERM"));
    assert!(stubborn_child.signals().contains(&"SIGKILL"));
    assert!(stubborn_manager.list().is_empty());
}

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use thiserror::Error;
use tokio::process::{Child, Command};
use tokio::sync::{Mutex as AsyncMutex, broadcast, mpsc, watch};

use crate::browser::{
    BrowserCandidate, BrowserError, Platform, browser_candidates, build_chrome_arguments,
    ensure_profile_directory, find_installed_browser, normalize_browser_url,
    remove_profile_directory,
};

pub const TUNNEL_PREFIX: &str = "external-browser:";
pub const DEFAULT_MAX_BROWSERS: usize = 4;
pub const DEFAULT_TUNNEL_TIMEOUT: Duration = Duration::from_secs(15);
pub const DEFAULT_SPAWN_TIMEOUT: Duration = Duration::from_secs(6);
pub const DEFAULT_EARLY_EXIT_WINDOW: Duration = Duration::from_millis(100);
pub const DEFAULT_TERMINATE_TIMEOUT: Duration = Duration::from_millis(1600);
pub const DEFAULT_CLOSE_ALL_TIMEOUT: Duration = Duration::from_millis(2500);
const FORCE_KILL_WAIT: Duration = Duration::from_millis(250);
const SUPERVISOR_POLL_INTERVAL: Duration = Duration::from_millis(20);

pub type BrowserEventHandler = Arc<dyn Fn(BrowserEvent) + Send + Sync>;
pub type BrowserFinder = Arc<dyn Fn() -> Option<BrowserCandidate> + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BrowserManagerError {
    #[error("{0}")]
    InvalidArgument(String),
    #[error("工作区已锁定")]
    WorkspaceLocked,
    #[error("节点不存在")]
    MachineNotFound,
    #[error("节点解析失败: {0}")]
    MachineResolveFailed(String),
    #[error("节点当前离线")]
    MachineOffline,
    #[error(
        "未检测到本机 Chrome / Chromium / Edge / Brave；OrbitDesk 不会自动下载浏览器，请先自行安装"
    )]
    ChromeNotFound,
    #[error("{0}")]
    ChromeProfileUnsafe(String),
    #[error("{0}")]
    ChromeSpawnFailed(String),
    #[error("本机浏览器操作已取消")]
    ChromeAborted,
    #[error("{0}")]
    TunnelFailed(String),
}

impl BrowserManagerError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidArgument(_) => "INVALID_ARGUMENT",
            Self::WorkspaceLocked => "WORKSPACE_LOCKED",
            Self::MachineNotFound => "MACHINE_NOT_FOUND",
            Self::MachineResolveFailed(_) => "MACHINE_RESOLVE_FAILED",
            Self::MachineOffline => "MACHINE_OFFLINE",
            Self::ChromeNotFound => "CHROME_NOT_FOUND",
            Self::ChromeProfileUnsafe(_) => "CHROME_PROFILE_UNSAFE",
            Self::ChromeSpawnFailed(_) => "CHROME_SPAWN_FAILED",
            Self::ChromeAborted => "CHROME_ABORTED",
            Self::TunnelFailed(_) => "TUNNEL_FAILED",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserMachine {
    pub id: String,
    pub name: String,
    pub online: bool,
}

#[async_trait]
pub trait MachineResolver: Send + Sync {
    async fn resolve(
        &self,
        machine_id: &str,
    ) -> Result<Option<BrowserMachine>, BrowserManagerError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelStateEvent {
    pub tunnel_id: String,
    pub status: String,
    pub error: String,
}

#[async_trait]
pub trait TunnelProvider: Send + Sync {
    async fn open_socks(&self, machine: &BrowserMachine, tunnel_id: &str) -> Result<u16, String>;
    async fn close(&self, tunnel_id: &str) -> Result<(), String>;

    fn subscribe(&self) -> Option<broadcast::Receiver<TunnelStateEvent>> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserExit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub error: Option<String>,
}

impl BrowserExit {
    pub fn exited(code: Option<i32>) -> Self {
        Self {
            code,
            signal: None,
            error: None,
        }
    }

    fn failed(message: impl Into<String>) -> Self {
        Self {
            code: None,
            signal: None,
            error: Some(message.into()),
        }
    }
}

#[async_trait]
pub trait BrowserChild: Send + Sync {
    fn pid(&self) -> u32;
    async fn wait(&self) -> BrowserExit;
    fn request_terminate(&self);
    fn force_terminate(&self);
}

#[async_trait]
pub trait ProcessLauncher: Send + Sync {
    async fn launch(
        &self,
        executable: &Path,
        arguments: &[String],
    ) -> Result<Box<dyn BrowserChild>, String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SupervisorCommand {
    Terminate,
    ForceTerminate,
}

struct RealBrowserChild {
    pid: u32,
    commands: mpsc::UnboundedSender<SupervisorCommand>,
    exited: watch::Receiver<Option<BrowserExit>>,
}

impl RealBrowserChild {
    fn spawn(mut child: Child) -> Result<Self, String> {
        let pid = child.id().ok_or_else(|| "浏览器进程没有 PID".to_owned())?;
        let (command_tx, mut command_rx) = mpsc::unbounded_channel();
        let (exit_tx, exit_rx) = watch::channel(None);

        tokio::spawn(async move {
            let mut interval = tokio::time::interval(SUPERVISOR_POLL_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            interval.tick().await;
            let mut commands_closed = false;
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        exit_tx.send_replace(Some(exit_from_status(status)));
                        return;
                    }
                    Ok(None) => {}
                    Err(error) => {
                        exit_tx.send_replace(Some(BrowserExit::failed(format!(
                            "等待浏览器退出失败：{error}"
                        ))));
                        return;
                    }
                }

                let command = if commands_closed {
                    interval.tick().await;
                    None
                } else {
                    tokio::select! {
                        command = command_rx.recv() => {
                            if command.is_none() {
                                commands_closed = true;
                            }
                            command
                        }
                        _ = interval.tick() => None,
                    }
                };

                if matches!(
                    command,
                    Some(SupervisorCommand::Terminate | SupervisorCommand::ForceTerminate)
                ) {
                    let _ = child.start_kill();
                }
            }
        });

        Ok(Self {
            pid,
            commands: command_tx,
            exited: exit_rx,
        })
    }
}

impl Drop for RealBrowserChild {
    fn drop(&mut self) {
        let _ = self.commands.send(SupervisorCommand::Terminate);
    }
}

#[async_trait]
impl BrowserChild for RealBrowserChild {
    fn pid(&self) -> u32 {
        self.pid
    }

    async fn wait(&self) -> BrowserExit {
        let mut receiver = self.exited.clone();
        match receiver.wait_for(Option::is_some).await {
            Ok(value) => value
                .as_ref()
                .cloned()
                .unwrap_or_else(|| BrowserExit::failed("浏览器退出状态不可用")),
            Err(error) => BrowserExit::failed(format!("等待浏览器退出失败：{error}")),
        }
    }

    fn request_terminate(&self) {
        let _ = self.commands.send(SupervisorCommand::Terminate);
    }

    fn force_terminate(&self) {
        let _ = self.commands.send(SupervisorCommand::ForceTerminate);
    }
}

fn exit_from_status(status: std::process::ExitStatus) -> BrowserExit {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        BrowserExit {
            code: status.code(),
            signal: status.signal(),
            error: None,
        }
    }
    #[cfg(not(unix))]
    {
        BrowserExit {
            code: status.code(),
            signal: None,
            error: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemProcessLauncher;

impl SystemProcessLauncher {
    fn command(executable: &Path, arguments: &[String]) -> Command {
        let mut command = Command::new(executable);
        command
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .env_clear();
        for key in SAFE_ENVIRONMENT_KEYS {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command
    }
}

const SAFE_ENVIRONMENT_KEYS: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "PATH",
    "SHELL",
    "LANG",
    "LC_ALL",
    "TMPDIR",
    "TMP",
    "TEMP",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "HOMEDRIVE",
    "HOMEPATH",
];

#[async_trait]
impl ProcessLauncher for SystemProcessLauncher {
    async fn launch(
        &self,
        executable: &Path,
        arguments: &[String],
    ) -> Result<Box<dyn BrowserChild>, String> {
        let child = Self::command(executable, arguments)
            .spawn()
            .map_err(|error| error.to_string())?;
        Ok(Box::new(RealBrowserChild::spawn(child)?))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserEventKind {
    Closed,
    SpawnError,
    TunnelError,
}

impl BrowserEventKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::SpawnError => "spawn-error",
            Self::TunnelError => "tunnel-error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserEvent {
    pub kind: BrowserEventKind,
    pub machine_id: String,
    pub browser_id: String,
    pub browser_name: String,
    pub reason: String,
    pub error: String,
    pub exit_code: Option<i32>,
    pub exit_signal: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserSummary {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserInfo {
    pub available: bool,
    pub browser: Option<BrowserSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserOpenResult {
    pub mode: String,
    pub reused: bool,
    pub machine_id: String,
    pub browser_id: String,
    pub browser_name: String,
    pub proxy_port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserProcessInfo {
    pub machine_id: String,
    pub name: String,
    pub mode: String,
    pub browser_id: String,
    pub browser_name: String,
    pub proxy_port: u16,
    pub tunnel_state: String,
    pub tunnel_error: String,
}

#[derive(Clone)]
pub struct BrowserManagerConfig {
    pub user_data_directory: PathBuf,
    pub home_directory: PathBuf,
    pub environment: BTreeMap<String, String>,
    pub max_browsers: usize,
    pub tunnel_timeout: Duration,
    pub spawn_timeout: Duration,
    pub early_exit_window: Duration,
    pub terminate_timeout: Duration,
    pub close_all_timeout: Duration,
}

impl BrowserManagerConfig {
    pub fn new(user_data_directory: impl Into<PathBuf>) -> Self {
        let environment = std::env::vars().collect::<BTreeMap<_, _>>();
        let home_directory = environment
            .get("HOME")
            .or_else(|| environment.get("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            user_data_directory: user_data_directory.into(),
            home_directory,
            environment,
            max_browsers: DEFAULT_MAX_BROWSERS,
            tunnel_timeout: DEFAULT_TUNNEL_TIMEOUT,
            spawn_timeout: DEFAULT_SPAWN_TIMEOUT,
            early_exit_window: DEFAULT_EARLY_EXIT_WINDOW,
            terminate_timeout: DEFAULT_TERMINATE_TIMEOUT,
            close_all_timeout: DEFAULT_CLOSE_ALL_TIMEOUT,
        }
    }
}

pub struct BrowserManagerDependencies {
    pub tunnel: Arc<dyn TunnelProvider>,
    pub resolver: Arc<dyn MachineResolver>,
    pub launcher: Option<Arc<dyn ProcessLauncher>>,
    pub browser_finder: Option<BrowserFinder>,
    pub event_handler: Option<BrowserEventHandler>,
}

#[derive(Clone)]
pub struct BrowserManager {
    inner: Arc<ManagerInner>,
}

struct ManagerInner {
    config: BrowserManagerConfig,
    tunnel: Arc<dyn TunnelProvider>,
    resolver: Arc<dyn MachineResolver>,
    launcher: Arc<dyn ProcessLauncher>,
    finder: BrowserFinder,
    event_handler: Option<BrowserEventHandler>,
    entries: Mutex<HashMap<String, Arc<EntryRecord>>>,
    pending: Mutex<HashMap<String, Arc<PendingOpen>>>,
    admission: AsyncMutex<()>,
    generation: AtomicU64,
    sequence: AtomicU64,
    closed: AtomicBool,
    close_tx: watch::Sender<bool>,
}

struct PendingOpen {
    generation: u64,
    cancel_tx: watch::Sender<bool>,
    result_tx: watch::Sender<Option<Result<BrowserOpenResult, BrowserManagerError>>>,
    result_rx: watch::Receiver<Option<Result<BrowserOpenResult, BrowserManagerError>>>,
}

impl PendingOpen {
    fn new(generation: u64) -> Self {
        let (cancel_tx, _) = watch::channel(false);
        let (result_tx, result_rx) = watch::channel(None);
        Self {
            generation,
            cancel_tx,
            result_tx,
            result_rx,
        }
    }

    fn cancel(&self) {
        self.cancel_tx.send_replace(true);
    }

    fn is_cancelled(&self) -> bool {
        *self.cancel_tx.borrow()
    }

    fn complete(&self, result: Result<BrowserOpenResult, BrowserManagerError>) {
        self.result_tx.send_replace(Some(result));
    }

    async fn wait(&self) -> Result<BrowserOpenResult, BrowserManagerError> {
        let mut receiver = self.result_rx.clone();
        match receiver.wait_for(Option::is_some).await {
            Ok(value) => value
                .as_ref()
                .cloned()
                .unwrap_or(Err(BrowserManagerError::ChromeAborted)),
            Err(_) => Err(BrowserManagerError::ChromeAborted),
        }
    }
}

#[derive(Default)]
struct EntryState {
    closing: bool,
    exited: bool,
    tunnel_terminated: bool,
    tunnel_state: String,
    tunnel_error: String,
}

struct EntryRecord {
    machine: BrowserMachine,
    browser: BrowserCandidate,
    proxy_port: u16,
    tunnel_id: String,
    child: Box<dyn BrowserChild>,
    sequence: u64,
    state: Mutex<EntryState>,
    termination: AsyncMutex<()>,
    tunnel_closed: AtomicBool,
}

impl EntryRecord {
    fn new(
        machine: BrowserMachine,
        browser: BrowserCandidate,
        proxy_port: u16,
        tunnel_id: String,
        child: Box<dyn BrowserChild>,
        sequence: u64,
    ) -> Self {
        Self {
            machine,
            browser,
            proxy_port,
            tunnel_id,
            child,
            sequence,
            state: Mutex::new(EntryState {
                tunnel_state: "running".to_owned(),
                ..EntryState::default()
            }),
            termination: AsyncMutex::new(()),
            tunnel_closed: AtomicBool::new(false),
        }
    }

    fn snapshot_state(&self) -> EntryState {
        let state = lock_unpoisoned(&self.state);
        EntryState {
            closing: state.closing,
            exited: state.exited,
            tunnel_terminated: state.tunnel_terminated,
            tunnel_state: state.tunnel_state.clone(),
            tunnel_error: state.tunnel_error.clone(),
        }
    }

    fn is_exited_or_closing(&self) -> bool {
        let state = lock_unpoisoned(&self.state);
        state.exited || state.closing
    }

    fn mark_closing(&self) {
        lock_unpoisoned(&self.state).closing = true;
    }

    fn finish_exit(&self) -> (bool, bool) {
        let mut state = lock_unpoisoned(&self.state);
        if state.exited {
            return (false, state.closing);
        }
        state.exited = true;
        (true, state.closing)
    }

    fn mark_tunnel_failure(&self, status: String, error: String) -> bool {
        let mut state = lock_unpoisoned(&self.state);
        if state.closing || state.exited || state.tunnel_terminated {
            return false;
        }
        state.closing = true;
        state.tunnel_terminated = true;
        state.tunnel_state = status;
        state.tunnel_error = error;
        true
    }

    fn open_result(&self, reused: bool) -> BrowserOpenResult {
        BrowserOpenResult {
            mode: "external".to_owned(),
            reused,
            machine_id: self.machine.id.clone(),
            browser_id: self.browser.id.clone(),
            browser_name: self.browser.name.clone(),
            proxy_port: self.proxy_port,
        }
    }

    fn process_info(&self) -> BrowserProcessInfo {
        let state = self.snapshot_state();
        BrowserProcessInfo {
            machine_id: self.machine.id.clone(),
            name: self.machine.name.clone(),
            mode: "external".to_owned(),
            browser_id: self.browser.id.clone(),
            browser_name: self.browser.name.clone(),
            proxy_port: self.proxy_port,
            tunnel_state: state.tunnel_state,
            tunnel_error: state.tunnel_error,
        }
    }
}

#[derive(Default)]
struct OpenAttempt {
    tunnel_started: bool,
    child: Option<Box<dyn BrowserChild>>,
}

impl BrowserManager {
    pub fn new(
        config: BrowserManagerConfig,
        tunnel: Arc<dyn TunnelProvider>,
        resolver: Arc<dyn MachineResolver>,
    ) -> Self {
        Self::with_dependencies(
            config,
            BrowserManagerDependencies {
                tunnel,
                resolver,
                launcher: None,
                browser_finder: None,
                event_handler: None,
            },
        )
    }

    pub fn with_dependencies(
        config: BrowserManagerConfig,
        dependencies: BrowserManagerDependencies,
    ) -> Self {
        let finder_config = config.clone();
        let finder = dependencies
            .browser_finder
            .unwrap_or_else(|| Arc::new(move || default_browser_finder(&finder_config)));
        let (close_tx, close_rx) = watch::channel(false);
        let inner = Arc::new(ManagerInner {
            config,
            tunnel: dependencies.tunnel,
            resolver: dependencies.resolver,
            launcher: dependencies
                .launcher
                .unwrap_or_else(|| Arc::new(SystemProcessLauncher)),
            finder,
            event_handler: dependencies.event_handler,
            entries: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            admission: AsyncMutex::new(()),
            generation: AtomicU64::new(0),
            sequence: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            close_tx,
        });
        let manager = Self { inner };
        if let Some(receiver) = manager.inner.tunnel.subscribe()
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            let weak = Arc::downgrade(&manager.inner);
            handle.spawn(tunnel_event_loop(receiver, close_rx, weak));
        }
        manager
    }

    pub fn info(&self) -> BrowserInfo {
        match (self.inner.finder)() {
            Some(browser) => BrowserInfo {
                available: true,
                browser: Some(BrowserSummary {
                    id: browser.id,
                    name: browser.name,
                }),
            },
            None => BrowserInfo {
                available: false,
                browser: None,
            },
        }
    }

    pub fn list(&self) -> Vec<BrowserProcessInfo> {
        let mut entries = lock_unpoisoned(&self.inner.entries)
            .values()
            .cloned()
            .collect::<Vec<_>>();
        entries.sort_by_key(|entry| entry.sequence);
        entries
            .iter()
            .filter(|entry| !entry.snapshot_state().exited)
            .map(|entry| entry.process_info())
            .collect()
    }

    pub async fn open(
        &self,
        machine_id: &str,
        initial_url: &str,
    ) -> Result<BrowserOpenResult, BrowserManagerError> {
        let machine_id = machine_id.trim();
        if machine_id.is_empty() {
            return Err(BrowserManagerError::InvalidArgument(
                "缺少节点标识".to_owned(),
            ));
        }
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(BrowserManagerError::ChromeAborted);
        }
        if let Some(entry) = self.inner.active_entry(machine_id) {
            return Ok(entry.open_result(true));
        }

        let normalized_url = normalize_browser_url(initial_url).map_err(map_browser_error)?;
        let browser = (self.inner.finder)().ok_or(BrowserManagerError::ChromeNotFound)?;
        let generation = self.inner.generation.load(Ordering::SeqCst);
        let (pending, created) = self.inner.get_or_create_pending(machine_id, generation)?;

        if created {
            let inner = Arc::clone(&self.inner);
            let machine_id = machine_id.to_owned();
            let task_pending = Arc::clone(&pending);
            tokio::spawn(async move {
                let result = inner
                    .open_attempt(
                        &machine_id,
                        normalized_url,
                        browser,
                        Arc::clone(&task_pending),
                        generation,
                    )
                    .await;
                inner.remove_pending_if_same(&machine_id, &task_pending);
                task_pending.complete(result);
            });
        }

        pending.wait().await
    }

    pub async fn close_machine(&self, machine_id: &str) -> bool {
        let machine_id = machine_id.trim();
        let pending = self.inner.pending_for(machine_id);
        let entry = self.inner.entry_for(machine_id);
        if pending.is_none() && entry.is_none() {
            return false;
        }

        if let Some(pending) = pending {
            pending.cancel();
            let _ = pending.wait().await;
        }
        if let Some(entry) = self.inner.entry_for(machine_id) {
            self.inner.terminate_entry(&entry).await;
        }
        true
    }

    pub async fn close_all(&self) -> bool {
        let (pending, entries) = {
            let mut pending_map = lock_unpoisoned(&self.inner.pending);
            self.inner.closed.store(true, Ordering::SeqCst);
            self.inner.generation.fetch_add(1, Ordering::SeqCst);
            self.inner.close_tx.send_replace(true);
            let pending = pending_map.values().cloned().collect::<Vec<_>>();
            pending_map.clear();
            for item in &pending {
                item.cancel();
            }
            let entries = lock_unpoisoned(&self.inner.entries)
                .values()
                .cloned()
                .collect::<Vec<_>>();
            (pending, entries)
        };

        let mut tasks = tokio::task::JoinSet::new();
        for pending in pending {
            tasks.spawn(async move {
                let _ = pending.wait().await;
            });
        }
        for entry in entries {
            let inner = Arc::clone(&self.inner);
            tasks.spawn(async move {
                inner.terminate_entry(&entry).await;
            });
        }
        let drain = async { while tasks.join_next().await.is_some() {} };
        let _ = tokio::time::timeout(self.inner.config.close_all_timeout, drain).await;
        lock_unpoisoned(&self.inner.entries).clear();
        lock_unpoisoned(&self.inner.pending).clear();
        true
    }

    pub fn remove_profile(&self, machine_id: &str) -> Result<(), BrowserManagerError> {
        remove_profile_directory(&self.inner.config.user_data_directory, machine_id)
            .map_err(map_browser_error)
    }
}

impl ManagerInner {
    fn effective_max_browsers(&self) -> usize {
        self.config.max_browsers.max(1)
    }

    fn active_entry(&self, machine_id: &str) -> Option<Arc<EntryRecord>> {
        let mut entries = lock_unpoisoned(&self.entries);
        let entry = entries.get(machine_id).cloned()?;
        if entry.is_exited_or_closing() {
            entries.remove(machine_id);
            None
        } else {
            Some(entry)
        }
    }

    fn entry_for(&self, machine_id: &str) -> Option<Arc<EntryRecord>> {
        lock_unpoisoned(&self.entries).get(machine_id).cloned()
    }

    fn pending_for(&self, machine_id: &str) -> Option<Arc<PendingOpen>> {
        lock_unpoisoned(&self.pending).get(machine_id).cloned()
    }

    fn get_or_create_pending(
        &self,
        machine_id: &str,
        generation: u64,
    ) -> Result<(Arc<PendingOpen>, bool), BrowserManagerError> {
        let mut pending = lock_unpoisoned(&self.pending);
        if self.closed.load(Ordering::SeqCst)
            || self.generation.load(Ordering::SeqCst) != generation
        {
            return Err(BrowserManagerError::ChromeAborted);
        }
        if let Some(existing) = pending.get(machine_id)
            && existing.generation == generation
        {
            return Ok((Arc::clone(existing), false));
        }
        let created = Arc::new(PendingOpen::new(generation));
        pending.insert(machine_id.to_owned(), Arc::clone(&created));
        Ok((created, true))
    }

    fn remove_pending_if_same(&self, machine_id: &str, pending: &Arc<PendingOpen>) {
        let mut map = lock_unpoisoned(&self.pending);
        if map
            .get(machine_id)
            .is_some_and(|existing| Arc::ptr_eq(existing, pending))
        {
            map.remove(machine_id);
        }
    }

    fn remove_entry_if_same(&self, entry: &Arc<EntryRecord>) {
        let mut entries = lock_unpoisoned(&self.entries);
        if entries
            .get(&entry.machine.id)
            .is_some_and(|existing| Arc::ptr_eq(existing, entry))
        {
            entries.remove(&entry.machine.id);
        }
    }

    async fn open_attempt(
        self: &Arc<Self>,
        machine_id: &str,
        initial_url: String,
        browser: BrowserCandidate,
        pending: Arc<PendingOpen>,
        generation: u64,
    ) -> Result<BrowserOpenResult, BrowserManagerError> {
        let mut attempt = OpenAttempt::default();
        let result = self
            .try_open(
                machine_id,
                initial_url,
                browser,
                &pending,
                generation,
                &mut attempt,
            )
            .await;
        if result.is_err() {
            self.cleanup_attempt(machine_id, &attempt).await;
        }
        result
    }

    async fn try_open(
        self: &Arc<Self>,
        machine_id: &str,
        initial_url: String,
        browser: BrowserCandidate,
        pending: &PendingOpen,
        generation: u64,
        attempt: &mut OpenAttempt,
    ) -> Result<BrowserOpenResult, BrowserManagerError> {
        if self.is_cancelled(pending, generation) {
            return Err(BrowserManagerError::ChromeAborted);
        }

        let machine = tokio::select! {
            _ = wait_cancelled(pending.cancel_tx.subscribe(), Arc::clone(self), generation) => {
                return Err(BrowserManagerError::ChromeAborted);
            }
            resolved = self.resolver.resolve(machine_id) => resolved?,
        }
        .ok_or(BrowserManagerError::MachineNotFound)?;
        if !machine.online {
            return Err(BrowserManagerError::MachineOffline);
        }

        {
            let _admission = self.admission.lock().await;
            self.prune_locked().await;
        }
        if self.is_cancelled(pending, generation) {
            return Err(BrowserManagerError::ChromeAborted);
        }

        let profile_directory =
            ensure_profile_directory(&self.config.user_data_directory, machine_id)
                .map_err(map_browser_error)?;

        let tunnel_id = format!("{TUNNEL_PREFIX}{machine_id}");
        attempt.tunnel_started = true;
        let proxy_port = tokio::select! {
            _ = wait_cancelled(pending.cancel_tx.subscribe(), Arc::clone(self), generation) => {
                return Err(BrowserManagerError::ChromeAborted);
            }
            result = tokio::time::timeout(
                self.config.tunnel_timeout,
                self.tunnel.open_socks(&machine, &tunnel_id),
            ) => match result {
                Ok(Ok(port)) if port != 0 => port,
                Ok(Ok(_)) => {
                    return Err(BrowserManagerError::TunnelFailed(
                        "节点 SOCKS 代理返回了无效端口".to_owned(),
                    ));
                }
                Ok(Err(error)) => {
                    return Err(BrowserManagerError::TunnelFailed(format!(
                        "建立节点 SOCKS 代理失败：{error}"
                    )));
                }
                Err(_) => {
                    return Err(BrowserManagerError::TunnelFailed(
                        "建立节点 SOCKS 代理超时".to_owned(),
                    ));
                }
            },
        };

        if self.is_cancelled(pending, generation) {
            return Err(BrowserManagerError::ChromeAborted);
        }
        let arguments = build_chrome_arguments(proxy_port, &profile_directory, &initial_url)
            .map_err(map_browser_error)?;

        let child = tokio::select! {
            _ = wait_cancelled(pending.cancel_tx.subscribe(), Arc::clone(self), generation) => {
                return Err(BrowserManagerError::ChromeAborted);
            }
            launched = tokio::time::timeout(
                self.config.spawn_timeout,
                self.launcher.launch(&browser.executable, &arguments),
            ) => match launched {
                Ok(Ok(child)) => child,
                Ok(Err(error)) => {
                    return Err(BrowserManagerError::ChromeSpawnFailed(format!(
                        "无法启动本机 {}：{error}",
                        browser.name
                    )));
                }
                Err(_) => {
                    return Err(BrowserManagerError::ChromeSpawnFailed(format!(
                        "启动本机 {} 超时",
                        browser.name
                    )));
                }
            },
        };
        attempt.child = Some(child);

        enum StartupSignal {
            Exited(BrowserExit),
            Cancelled,
            Alive,
        }
        let child = attempt.child.take().expect("child stored above");
        let startup = {
            let wait = child.wait();
            tokio::select! {
                biased;
                exit = wait => StartupSignal::Exited(exit),
                _ = wait_cancelled(
                    pending.cancel_tx.subscribe(),
                    Arc::clone(self),
                    generation,
                ) => StartupSignal::Cancelled,
                _ = tokio::time::sleep(self.config.early_exit_window) => StartupSignal::Alive,
            }
        };
        match startup {
            StartupSignal::Exited(exit) => {
                return Err(early_exit_error(&browser, &exit));
            }
            StartupSignal::Cancelled => {
                attempt.child = Some(child);
                return Err(BrowserManagerError::ChromeAborted);
            }
            StartupSignal::Alive => {
                attempt.child = Some(child);
            }
        }

        let _admission = self.admission.lock().await;
        if self.is_cancelled(pending, generation) {
            return Err(BrowserManagerError::ChromeAborted);
        }
        self.prune_locked().await;
        if self.is_cancelled(pending, generation) {
            return Err(BrowserManagerError::ChromeAborted);
        }

        let sequence = self.sequence.fetch_add(1, Ordering::SeqCst);
        let child = attempt
            .child
            .take()
            .expect("child retained through startup");
        let entry = Arc::new(EntryRecord::new(
            machine, browser, proxy_port, tunnel_id, child, sequence,
        ));
        lock_unpoisoned(&self.entries).insert(entry.machine.id.clone(), Arc::clone(&entry));
        drop(_admission);

        let inner = Arc::clone(self);
        let monitored = Arc::clone(&entry);
        tokio::spawn(async move {
            let exit = monitored.child.wait().await;
            inner.handle_child_exit(&monitored, exit).await;
        });

        Ok(entry.open_result(false))
    }

    fn is_cancelled(&self, pending: &PendingOpen, generation: u64) -> bool {
        pending.is_cancelled()
            || self.closed.load(Ordering::SeqCst)
            || self.generation.load(Ordering::SeqCst) != generation
    }

    async fn prune_locked(&self) {
        loop {
            let oldest = {
                let entries = lock_unpoisoned(&self.entries);
                if entries.len() < self.effective_max_browsers() {
                    break;
                }
                entries.values().min_by_key(|entry| entry.sequence).cloned()
            };
            let Some(oldest) = oldest else {
                break;
            };
            self.terminate_entry(&oldest).await;
        }
    }

    async fn cleanup_attempt(&self, machine_id: &str, attempt: &OpenAttempt) {
        if let Some(child) = attempt.child.as_deref() {
            child.request_terminate();
            if tokio::time::timeout(self.config.terminate_timeout, child.wait())
                .await
                .is_err()
            {
                child.force_terminate();
                let _ = tokio::time::timeout(FORCE_KILL_WAIT, child.wait()).await;
            }
        }
        if attempt.tunnel_started {
            let _ = self
                .tunnel
                .close(&format!("{TUNNEL_PREFIX}{machine_id}"))
                .await;
        }
    }

    async fn close_entry_tunnel(&self, entry: &EntryRecord) {
        if !entry.tunnel_closed.swap(true, Ordering::SeqCst) {
            let _ = self.tunnel.close(&entry.tunnel_id).await;
        }
    }

    async fn terminate_entry(&self, entry: &Arc<EntryRecord>) {
        let _termination = entry.termination.lock().await;
        entry.mark_closing();
        self.close_entry_tunnel(entry).await;

        if !entry.snapshot_state().exited {
            entry.child.request_terminate();
            if tokio::time::timeout(self.config.terminate_timeout, entry.child.wait())
                .await
                .is_err()
            {
                entry.child.force_terminate();
                let _ = tokio::time::timeout(FORCE_KILL_WAIT, entry.child.wait()).await;
            }
        }
        entry.finish_exit();
        self.remove_entry_if_same(entry);
    }

    async fn handle_child_exit(&self, entry: &Arc<EntryRecord>, exit: BrowserExit) {
        let (first, closing) = entry.finish_exit();
        self.remove_entry_if_same(entry);
        self.close_entry_tunnel(entry).await;
        if !first || closing {
            return;
        }

        if let Some(error) = exit.error {
            self.emit(BrowserEvent {
                kind: BrowserEventKind::SpawnError,
                machine_id: entry.machine.id.clone(),
                browser_id: entry.browser.id.clone(),
                browser_name: entry.browser.name.clone(),
                reason: "chrome-error".to_owned(),
                error,
                exit_code: None,
                exit_signal: None,
            });
        } else {
            self.emit(BrowserEvent {
                kind: BrowserEventKind::Closed,
                machine_id: entry.machine.id.clone(),
                browser_id: entry.browser.id.clone(),
                browser_name: entry.browser.name.clone(),
                reason: "chrome-exited".to_owned(),
                error: String::new(),
                exit_code: exit.code,
                exit_signal: exit.signal,
            });
        }
    }

    async fn handle_tunnel_event(self: &Arc<Self>, event: TunnelStateEvent) {
        let Some(machine_id) = event.tunnel_id.strip_prefix(TUNNEL_PREFIX) else {
            return;
        };
        if event.status != "error" && event.status != "closed" {
            return;
        }
        let Some(entry) = self.entry_for(machine_id) else {
            return;
        };
        if !entry.mark_tunnel_failure(event.status, event.error.clone()) {
            return;
        }
        self.emit(BrowserEvent {
            kind: BrowserEventKind::TunnelError,
            machine_id: entry.machine.id.clone(),
            browser_id: entry.browser.id.clone(),
            browser_name: entry.browser.name.clone(),
            reason: "tunnel-error".to_owned(),
            error: event.error,
            exit_code: None,
            exit_signal: None,
        });
        self.terminate_entry(&entry).await;
    }

    fn emit(&self, event: BrowserEvent) {
        let Some(handler) = &self.event_handler else {
            return;
        };
        let handler = Arc::clone(handler);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            handler(event);
        }));
    }
}

async fn tunnel_event_loop(
    mut receiver: broadcast::Receiver<TunnelStateEvent>,
    mut close_rx: watch::Receiver<bool>,
    inner: std::sync::Weak<ManagerInner>,
) {
    loop {
        tokio::select! {
            result = receiver.recv() => match result {
                Ok(event) => {
                    if let Some(inner) = inner.upgrade() {
                        tokio::spawn(async move {
                            inner.handle_tunnel_event(event).await;
                        });
                    } else {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            changed = close_rx.changed() => {
                if changed.is_err() || *close_rx.borrow() {
                    break;
                }
            }
        }
    }
}

async fn wait_cancelled(
    mut receiver: watch::Receiver<bool>,
    inner: Arc<ManagerInner>,
    generation: u64,
) {
    loop {
        if *receiver.borrow()
            || inner.closed.load(Ordering::SeqCst)
            || inner.generation.load(Ordering::SeqCst) != generation
        {
            return;
        }
        if receiver.changed().await.is_err() {
            return;
        }
    }
}

fn default_browser_finder(config: &BrowserManagerConfig) -> Option<BrowserCandidate> {
    let candidates = browser_candidates(
        Platform::current(),
        &config.home_directory,
        &config.environment,
    );
    find_installed_browser(&candidates)
}

fn early_exit_error(browser: &BrowserCandidate, exit: &BrowserExit) -> BrowserManagerError {
    if let Some(error) = &exit.error {
        return BrowserManagerError::ChromeSpawnFailed(format!(
            "无法启动本机 {}：{error}",
            browser.name
        ));
    }
    let detail = exit
        .code
        .map(|code| format!("退出码 {code}"))
        .or_else(|| exit.signal.map(|signal| format!("信号 {signal}")))
        .unwrap_or_else(|| "未知状态".to_owned());
    BrowserManagerError::ChromeSpawnFailed(format!(
        "本机 {} 启动后立即退出（{detail}）",
        browser.name
    ))
}

fn map_browser_error(error: BrowserError) -> BrowserManagerError {
    match error {
        BrowserError::ProfileUnsafe | BrowserError::Io(_) => {
            BrowserManagerError::ChromeProfileUnsafe(error.to_string())
        }
        BrowserError::ProfileOutsideRoot
        | BrowserError::MissingProfileDirectory
        | BrowserError::MissingUserDataDirectory
        | BrowserError::MissingMachineId
        | BrowserError::InvalidUrl
        | BrowserError::UnsupportedScheme
        | BrowserError::UrlTooLong
        | BrowserError::SearchTooLong
        | BrowserError::InvalidProxyPort => BrowserManagerError::InvalidArgument(error.to_string()),
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests;

//! Local shell PTY sessions for OrbitDesk.

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use portable_pty::{
    ChildKiller, CommandBuilder, ExitStatus, MasterPty, PtySize, native_pty_system,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::mpsc;
use zeroize::Zeroize;

const MAX_SHELL_CHARS: usize = 1_024;
const MAX_ARGS: usize = 64;
const MAX_ARG_CHARS: usize = 8_192;
const MAX_ENV_ENTRIES: usize = 128;
const MAX_ENV_KEY_CHARS: usize = 128;
const MAX_ENV_VALUE_CHARS: usize = 16_384;
const MAX_TERM_CHARS: usize = 64;
const MIN_DIMENSION: u16 = 1;
const MAX_DIMENSION: u16 = 1_000;
const MIN_EVENT_CAPACITY: usize = 4;
const MAX_EVENT_CAPACITY: usize = 4_096;
const MIN_OUTPUT_BUFFER_BYTES: usize = 16;
const MAX_OUTPUT_BUFFER_BYTES: usize = 16 * 1024 * 1024;
const READ_CHUNK_BYTES: usize = 8 * 1024;

#[derive(Debug, Error)]
pub enum LocalTerminalError {
    #[error("invalid local shell configuration: {0}")]
    InvalidSpec(String),
    #[error("failed to open a local PTY: {0}")]
    Pty(String),
    #[error("failed to start local shell: {0}")]
    Spawn(String),
    #[error("local terminal I/O failed: {0}")]
    Io(String),
    #[error("local terminal is closed")]
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalShellSpec {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "default_term")]
    pub term: String,
    #[serde(default = "default_cols")]
    pub cols: u16,
    #[serde(default = "default_rows")]
    pub rows: u16,
}

fn default_term() -> String {
    "xterm-256color".to_owned()
}

const fn default_cols() -> u16 {
    80
}

const fn default_rows() -> u16 {
    24
}

impl LocalShellSpec {
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env: BTreeMap::new(),
            term: default_term(),
            cols: default_cols(),
            rows: default_rows(),
        }
    }

    pub fn detect() -> Result<Self, LocalTerminalError> {
        detect_shell()
    }

    pub fn with_args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args = args.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    pub fn with_term(mut self, term: impl Into<String>) -> Self {
        self.term = term.into();
        self
    }

    pub fn with_size(mut self, cols: u16, rows: u16) -> Self {
        self.cols = cols;
        self.rows = rows;
        self
    }

    pub fn validate(&self) -> Result<(), LocalTerminalError> {
        validate_program(&self.program)?;
        if self.args.len() > MAX_ARGS {
            return Err(LocalTerminalError::InvalidSpec(format!(
                "shell arguments exceed {MAX_ARGS} entries"
            )));
        }
        for argument in &self.args {
            if argument.contains('\0') || argument.chars().count() > MAX_ARG_CHARS {
                return Err(LocalTerminalError::InvalidSpec(
                    "shell argument contains NUL or is too long".to_owned(),
                ));
            }
        }
        if let Some(cwd) = &self.cwd {
            validate_path(cwd, "working directory")?;
        }
        if self.env.len() > MAX_ENV_ENTRIES {
            return Err(LocalTerminalError::InvalidSpec(format!(
                "environment exceeds {MAX_ENV_ENTRIES} entries"
            )));
        }
        for (key, value) in &self.env {
            if !valid_env_key(key) {
                return Err(LocalTerminalError::InvalidSpec(format!(
                    "invalid environment variable name '{key}'"
                )));
            }
            if value.chars().count() > MAX_ENV_VALUE_CHARS || value.chars().any(char::is_control) {
                return Err(LocalTerminalError::InvalidSpec(format!(
                    "environment variable '{key}' contains control characters or is too long"
                )));
            }
        }
        if self.term.is_empty()
            || self.term.chars().count() > MAX_TERM_CHARS
            || self
                .term
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
        {
            return Err(LocalTerminalError::InvalidSpec(
                "TERM must be a non-empty token up to 64 characters".to_owned(),
            ));
        }
        validate_size(self.cols, self.rows)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTerminalOptions {
    pub event_capacity: usize,
    pub output_buffer_bytes: usize,
}

impl Default for LocalTerminalOptions {
    fn default() -> Self {
        Self {
            event_capacity: 64,
            output_buffer_bytes: 256 * 1024,
        }
    }
}

impl LocalTerminalOptions {
    pub fn validate(self) -> Result<(), LocalTerminalError> {
        if !(MIN_EVENT_CAPACITY..=MAX_EVENT_CAPACITY).contains(&self.event_capacity) {
            return Err(LocalTerminalError::InvalidSpec(format!(
                "event capacity must be between {MIN_EVENT_CAPACITY} and {MAX_EVENT_CAPACITY}"
            )));
        }
        if !(MIN_OUTPUT_BUFFER_BYTES..=MAX_OUTPUT_BUFFER_BYTES).contains(&self.output_buffer_bytes)
        {
            return Err(LocalTerminalError::InvalidSpec(format!(
                "output buffer size must be between {MIN_OUTPUT_BUFFER_BYTES} and {MAX_OUTPUT_BUFFER_BYTES} bytes"
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalExitStatus {
    pub code: Option<u32>,
    pub success: bool,
    pub signal: Option<String>,
}

impl From<ExitStatus> for LocalExitStatus {
    fn from(status: ExitStatus) -> Self {
        Self {
            code: Some(status.exit_code()),
            success: status.success(),
            signal: status.signal().map(str::to_owned),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalTerminalEvent {
    Output(Vec<u8>),
    Exit(LocalExitStatus),
}

struct BoundedOutput {
    bytes: Vec<u8>,
    capacity: usize,
}

impl BoundedOutput {
    fn new(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity.min(64 * 1024)),
            capacity,
        }
    }

    fn append(&mut self, chunk: &[u8]) {
        if chunk.len() >= self.capacity {
            self.bytes.zeroize();
            self.bytes.clear();
            self.bytes
                .extend_from_slice(&chunk[chunk.len().saturating_sub(self.capacity)..]);
            return;
        }
        let overflow = self
            .bytes
            .len()
            .saturating_add(chunk.len())
            .saturating_sub(self.capacity);
        if overflow > 0 {
            let removed = overflow.min(self.bytes.len());
            self.bytes[..removed].zeroize();
            self.bytes.drain(..removed);
        }
        self.bytes.extend_from_slice(chunk);
    }

    fn snapshot(&self) -> Vec<u8> {
        self.bytes.clone()
    }

    fn clear(&mut self) {
        self.bytes.zeroize();
        self.bytes.clear();
    }
}

impl Drop for BoundedOutput {
    fn drop(&mut self) {
        self.clear();
    }
}

struct FinishState {
    exit: Mutex<Option<LocalExitStatus>>,
    reader_done: AtomicBool,
    exit_emitted: AtomicBool,
    events: mpsc::Sender<LocalTerminalEvent>,
}

impl FinishState {
    fn maybe_emit_exit(&self) {
        if !self.reader_done.load(Ordering::Acquire)
            || self.exit_emitted.swap(true, Ordering::AcqRel)
        {
            return;
        }
        let exit = self.exit.lock().ok().and_then(|status| status.clone());
        if let Some(exit) = exit {
            let _ = self.events.blocking_send(LocalTerminalEvent::Exit(exit));
        }
    }
}

pub struct LocalTerminalSession {
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    killer: Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>,
    process_id: Option<u32>,
    output: Arc<Mutex<BoundedOutput>>,
    exit: Arc<FinishState>,
    closed: AtomicBool,
}

impl std::fmt::Debug for LocalTerminalSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LocalTerminalSession")
            .field("process_id", &self.process_id)
            .field("closed", &self.closed.load(Ordering::Acquire))
            .field("exit_status", &self.exit_status())
            .finish_non_exhaustive()
    }
}

impl LocalTerminalSession {
    pub fn spawn(
        spec: LocalShellSpec,
        options: LocalTerminalOptions,
    ) -> Result<(Self, mpsc::Receiver<LocalTerminalEvent>), LocalTerminalError> {
        spec.validate()?;
        options.validate()?;
        let cwd = resolve_cwd(spec.cwd.as_deref())?;
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(to_pty_size(spec.cols, spec.rows))
            .map_err(|error| LocalTerminalError::Pty(error.to_string()))?;
        let mut command = CommandBuilder::new(&spec.program);
        command.args(&spec.args);
        if let Some(cwd) = cwd {
            command.cwd(cwd);
        }
        command.env("TERM", &spec.term);
        command.env("COLORTERM", "truecolor");
        command.env("TERM_PROGRAM", "OrbitDesk");
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|error| LocalTerminalError::Pty(error.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|error| LocalTerminalError::Pty(error.to_string()))?;
        let mut child = pair
            .slave
            .spawn_command(command)
            .map_err(|error| LocalTerminalError::Spawn(error.to_string()))?;
        let process_id = child.process_id();
        let killer = child.clone_killer();
        drop(pair.slave);

        let (events_tx, events_rx) = mpsc::channel(options.event_capacity);
        let output = Arc::new(Mutex::new(BoundedOutput::new(options.output_buffer_bytes)));
        let finish = Arc::new(FinishState {
            exit: Mutex::new(None),
            reader_done: AtomicBool::new(false),
            exit_emitted: AtomicBool::new(false),
            events: events_tx,
        });

        let reader_output = Arc::clone(&output);
        let reader_finish = Arc::clone(&finish);
        thread::Builder::new()
            .name("orbit-local-pty-read".to_owned())
            .spawn(move || read_loop(reader, reader_output, reader_finish))
            .map_err(|error| LocalTerminalError::Io(error.to_string()))?;

        let wait_finish = Arc::clone(&finish);
        thread::Builder::new()
            .name("orbit-local-pty-wait".to_owned())
            .spawn(move || wait_loop(&mut *child, wait_finish))
            .map_err(|error| LocalTerminalError::Io(error.to_string()))?;

        Ok((
            Self {
                master: Mutex::new(Some(pair.master)),
                writer: Mutex::new(Some(writer)),
                killer: Mutex::new(Some(killer)),
                process_id,
                output,
                exit: finish,
                closed: AtomicBool::new(false),
            },
            events_rx,
        ))
    }

    pub fn spawn_default(
        options: LocalTerminalOptions,
    ) -> Result<(Self, mpsc::Receiver<LocalTerminalEvent>), LocalTerminalError> {
        Self::spawn(LocalShellSpec::detect()?, options)
    }

    pub fn process_id(&self) -> Option<u32> {
        self.process_id
    }

    pub fn write(&self, bytes: &[u8]) -> Result<(), LocalTerminalError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(LocalTerminalError::Closed);
        }
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| LocalTerminalError::Io("terminal writer lock poisoned".to_owned()))?;
        let writer = guard.as_mut().ok_or(LocalTerminalError::Closed)?;
        writer
            .write_all(bytes)
            .and_then(|()| writer.flush())
            .map_err(|error| LocalTerminalError::Io(error.to_string()))
    }

    /// Writes sensitive input and zeroizes the caller's buffer even when the write fails.
    pub fn write_sensitive(&self, input: &mut [u8]) -> Result<(), LocalTerminalError> {
        let result = self.write(input);
        input.zeroize();
        result
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), LocalTerminalError> {
        validate_size(cols, rows)?;
        if self.closed.load(Ordering::Acquire) {
            return Err(LocalTerminalError::Closed);
        }
        let guard = self
            .master
            .lock()
            .map_err(|_| LocalTerminalError::Io("terminal master lock poisoned".to_owned()))?;
        let master = guard.as_ref().ok_or(LocalTerminalError::Closed)?;
        master
            .resize(to_pty_size(cols, rows))
            .map_err(|error| LocalTerminalError::Pty(error.to_string()))
    }

    pub fn size(&self) -> Result<(u16, u16), LocalTerminalError> {
        let guard = self
            .master
            .lock()
            .map_err(|_| LocalTerminalError::Io("terminal master lock poisoned".to_owned()))?;
        let master = guard.as_ref().ok_or(LocalTerminalError::Closed)?;
        let size = master
            .get_size()
            .map_err(|error| LocalTerminalError::Pty(error.to_string()))?;
        Ok((size.cols, size.rows))
    }

    pub fn output_snapshot(&self) -> Vec<u8> {
        self.output
            .lock()
            .map(|output| output.snapshot())
            .unwrap_or_default()
    }

    pub fn clear_output(&self) {
        if let Ok(mut output) = self.output.lock() {
            output.clear();
        }
    }

    pub fn exit_status(&self) -> Option<LocalExitStatus> {
        self.exit.exit.lock().ok().and_then(|status| status.clone())
    }

    pub fn is_running(&self) -> bool {
        !self.closed.load(Ordering::Acquire) && self.exit_status().is_none()
    }

    pub fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Ok(mut killer) = self.killer.lock() {
            if let Some(killer) = killer.as_mut() {
                let _ = killer.kill();
            }
            killer.take();
        }
        if let Ok(mut writer) = self.writer.lock() {
            writer.take();
        }
        if let Ok(mut master) = self.master.lock() {
            master.take();
        }
    }

    pub fn kill(&self) -> Result<(), LocalTerminalError> {
        if self.exit_status().is_some() {
            return Ok(());
        }
        let mut guard = self
            .killer
            .lock()
            .map_err(|_| LocalTerminalError::Io("terminal killer lock poisoned".to_owned()))?;
        let killer = guard.as_mut().ok_or(LocalTerminalError::Closed)?;
        killer
            .kill()
            .map_err(|error| LocalTerminalError::Io(error.to_string()))
    }
}

impl Drop for LocalTerminalSession {
    fn drop(&mut self) {
        self.close();
    }
}

fn read_loop(
    mut reader: Box<dyn Read + Send>,
    output: Arc<Mutex<BoundedOutput>>,
    finish: Arc<FinishState>,
) {
    let mut buffer = vec![0_u8; READ_CHUNK_BYTES];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                let chunk = &buffer[..count];
                if let Ok(mut output) = output.lock() {
                    output.append(chunk);
                }
                if finish
                    .events
                    .blocking_send(LocalTerminalEvent::Output(chunk.to_vec()))
                    .is_err()
                {
                    break;
                }
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    buffer.zeroize();
    finish.reader_done.store(true, Ordering::Release);
    finish.maybe_emit_exit();
}

fn wait_loop(child: &mut dyn portable_pty::Child, finish: Arc<FinishState>) {
    let status = child.wait().map(Into::into).unwrap_or(LocalExitStatus {
        code: None,
        success: false,
        signal: None,
    });
    if let Ok(mut exit) = finish.exit.lock() {
        *exit = Some(status);
    }
    finish.maybe_emit_exit();
}

fn detect_shell() -> Result<LocalShellSpec, LocalTerminalError> {
    let spec = platform_shell()?;
    spec.validate()?;
    Ok(spec)
}

#[cfg(unix)]
fn platform_shell() -> Result<LocalShellSpec, LocalTerminalError> {
    if let Ok(shell) = std::env::var("SHELL") {
        let shell = shell.trim();
        if !shell.is_empty() && Path::new(shell).is_file() {
            return Ok(LocalShellSpec::new(shell));
        }
    }
    let passwd_shell = CommandBuilder::new_default_prog().get_shell();
    if !passwd_shell.trim().is_empty() && Path::new(passwd_shell.trim()).is_file() {
        return Ok(LocalShellSpec::new(passwd_shell.trim()));
    }
    Ok(LocalShellSpec::new("/bin/sh"))
}

#[cfg(windows)]
fn platform_shell() -> Result<LocalShellSpec, LocalTerminalError> {
    if let Ok(shell) = std::env::var("SHELL") {
        let shell = shell.trim();
        if is_windows_executable(Path::new(shell)) {
            let mut spec = LocalShellSpec::new(shell);
            if shell.to_ascii_lowercase().contains("bash") {
                spec.args = vec!["--login".to_owned(), "-i".to_owned()];
            }
            return Ok(spec);
        }
    }
    for candidate in ["pwsh.exe", "powershell.exe"] {
        if let Some(path) = find_on_path(candidate) {
            return Ok(LocalShellSpec::new(path.to_string_lossy()));
        }
    }
    for candidate in [
        r"C:\Program Files\Git\bin\bash.exe",
        r"C:\Program Files (x86)\Git\bin\bash.exe",
    ] {
        if is_windows_executable(Path::new(candidate)) {
            return Ok(LocalShellSpec::new(candidate).with_args(["--login", "-i"]));
        }
    }
    if let Some(path) = find_on_path("bash.exe") {
        return Ok(LocalShellSpec::new(path.to_string_lossy()).with_args(["--login", "-i"]));
    }
    let comspec = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".to_owned());
    Ok(LocalShellSpec::new(comspec))
}

#[cfg(not(any(unix, windows)))]
fn platform_shell() -> Result<LocalShellSpec, LocalTerminalError> {
    Err(LocalTerminalError::InvalidSpec(
        "local shell detection is not supported on this platform".to_owned(),
    ))
}

#[cfg(windows)]
fn find_on_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(program))
        .find(|candidate| is_windows_executable(candidate))
}

#[cfg(windows)]
fn is_windows_executable(path: &Path) -> bool {
    path.is_file()
}

fn resolve_cwd(cwd: Option<&Path>) -> Result<Option<PathBuf>, LocalTerminalError> {
    let Some(cwd) = cwd else {
        return Ok(None);
    };
    let expanded = expand_home(cwd);
    let metadata = std::fs::metadata(&expanded).map_err(|error| {
        LocalTerminalError::InvalidSpec(format!(
            "working directory {} is unavailable: {error}",
            expanded.display()
        ))
    })?;
    if !metadata.is_dir() {
        return Err(LocalTerminalError::InvalidSpec(format!(
            "working directory {} is not a directory",
            expanded.display()
        )));
    }
    Ok(Some(expanded))
}

fn expand_home(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        if let Some(home) = home {
            return if raw.len() <= 1 {
                home
            } else {
                home.join(&raw[2..])
            };
        }
    }
    path.to_path_buf()
}

fn validate_program(program: &str) -> Result<(), LocalTerminalError> {
    let trimmed = program.trim();
    if trimmed.is_empty()
        || trimmed != program
        || trimmed.chars().count() > MAX_SHELL_CHARS
        || trimmed.contains('\0')
        || trimmed.chars().any(char::is_control)
        || trimmed.ends_with(['/', '\\'])
    {
        return Err(LocalTerminalError::InvalidSpec(
            "shell program must be a non-empty executable name or path".to_owned(),
        ));
    }
    Ok(())
}

fn validate_path(path: &Path, label: &str) -> Result<(), LocalTerminalError> {
    let text = path.to_string_lossy();
    if text.trim().is_empty()
        || text.chars().count() > MAX_SHELL_CHARS * 4
        || text.chars().any(char::is_control)
    {
        return Err(LocalTerminalError::InvalidSpec(format!(
            "{label} is empty or contains control characters"
        )));
    }
    Ok(())
}

fn valid_env_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    key.len() <= MAX_ENV_KEY_CHARS
        && (first == b'_' || first.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}

fn validate_size(cols: u16, rows: u16) -> Result<(), LocalTerminalError> {
    if !(MIN_DIMENSION..=MAX_DIMENSION).contains(&cols)
        || !(MIN_DIMENSION..=MAX_DIMENSION).contains(&rows)
    {
        return Err(LocalTerminalError::InvalidSpec(format!(
            "terminal dimensions must be between {MIN_DIMENSION} and {MAX_DIMENSION}"
        )));
    }
    Ok(())
}

fn to_pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn collect_until_exit(
        receiver: &mut mpsc::Receiver<LocalTerminalEvent>,
        deadline: Duration,
    ) -> (Vec<u8>, LocalExitStatus) {
        let started = Instant::now();
        let mut output = Vec::new();
        loop {
            match receiver.try_recv() {
                Ok(LocalTerminalEvent::Output(bytes)) => output.extend_from_slice(&bytes),
                Ok(LocalTerminalEvent::Exit(status)) => return (output, status),
                Err(mpsc::error::TryRecvError::Empty) => {
                    assert!(
                        started.elapsed() < deadline,
                        "timed out waiting for local PTY output/exit"
                    );
                    thread::sleep(Duration::from_millis(10));
                }
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    panic!("local PTY event channel closed before exit")
                }
            }
        }
    }

    #[test]
    fn validates_specs_and_options() {
        assert!(LocalShellSpec::new("sh").validate().is_ok());
        assert!(LocalShellSpec::new("").validate().is_err());
        assert!(LocalShellSpec::new("sh\0").validate().is_err());
        assert!(
            LocalShellSpec::new("sh")
                .with_env("1BAD", "value")
                .validate()
                .is_err()
        );
        assert!(
            LocalShellSpec::new("sh")
                .with_env("GOOD_KEY", "value")
                .validate()
                .is_ok()
        );
        assert!(
            LocalShellSpec::new("sh")
                .with_size(0, 24)
                .validate()
                .is_err()
        );
        assert!(
            LocalTerminalOptions {
                event_capacity: 0,
                ..LocalTerminalOptions::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            LocalShellSpec::detect()
                .expect("detect shell")
                .validate()
                .is_ok()
        );
    }

    #[cfg(unix)]
    #[test]
    fn runs_command_captures_output_and_exit_code() {
        let spec =
            LocalShellSpec::new("/bin/sh").with_args(["-c", "printf 'orbit-local-ok\\n'; exit 7"]);
        let (session, mut events) =
            LocalTerminalSession::spawn(spec, LocalTerminalOptions::default()).expect("spawn");
        assert!(session.process_id().is_some());
        let (output, exit) = collect_until_exit(&mut events, Duration::from_secs(10));
        let output = String::from_utf8_lossy(&output);
        assert!(output.contains("orbit-local-ok"), "{output:?}");
        assert_eq!(exit.code, Some(7));
        assert!(!exit.success);
        assert!(session.output_snapshot().ends_with(b"orbit-local-ok\r\n"));
    }

    #[cfg(unix)]
    #[test]
    fn resizes_pty_and_reads_interactive_input() {
        let (session, mut events) = LocalTerminalSession::spawn(
            LocalShellSpec::new("/bin/sh")
                .with_args(["-c", "read _; stty size; printf 'stty-done\\n'"])
                .with_size(91, 27),
            LocalTerminalOptions::default(),
        )
        .expect("spawn");
        session.resize(101, 31).expect("resize");
        assert_eq!(session.size().expect("size"), (101, 31));
        session.write(b"\r").expect("release read barrier");
        let (output, exit) = collect_until_exit(&mut events, Duration::from_secs(10));
        let output = String::from_utf8_lossy(&output);
        assert!(output.contains("31 101"), "{output:?}");
        assert!(output.contains("stty-done"), "{output:?}");
        assert!(exit.success, "{exit:?}");
    }

    #[cfg(unix)]
    #[test]
    fn bounds_output_and_zeroizes_sensitive_input() {
        let (session, mut events) = LocalTerminalSession::spawn(
            LocalShellSpec::new("/bin/sh").with_args(["-c", "read _; printf 'sentinel-output\\n'"]),
            LocalTerminalOptions {
                event_capacity: 8,
                output_buffer_bytes: 16,
            },
        )
        .expect("spawn");
        let mut secret = b"\r".to_vec();
        session.write_sensitive(&mut secret).expect("write");
        assert!(secret.iter().all(|byte| *byte == 0));
        let (output, _) = collect_until_exit(&mut events, Duration::from_secs(10));
        assert!(String::from_utf8_lossy(&output).contains("sentinel-output"));
        let snapshot = session.output_snapshot();
        assert!(snapshot.len() <= 16);
        session.clear_output();
        assert!(session.output_snapshot().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn close_kills_running_shell_and_is_idempotent() {
        let (session, _events) = LocalTerminalSession::spawn(
            LocalShellSpec::new("/bin/sh"),
            LocalTerminalOptions::default(),
        )
        .expect("spawn");
        assert!(session.is_running());
        session.close();
        session.close();
        assert!(!session.is_running());
        assert!(matches!(
            session.write(b"echo nope\r"),
            Err(LocalTerminalError::Closed)
        ));
    }
}

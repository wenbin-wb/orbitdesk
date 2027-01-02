//! Local PTY sessions exposed through [`NativeRuntime`].

use std::fmt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

pub use orbit_local_terminal::{LocalExitStatus, LocalShellSpec, LocalTerminalOptions};
use orbit_local_terminal::{
    LocalTerminalError, LocalTerminalEvent, LocalTerminalSession as PtySession,
};
use tokio::sync::mpsc;
use zeroize::Zeroize as _;

use crate::browser::browser_runtime;
use crate::error::RuntimeError;
use crate::runtime::NativeRuntime;
use crate::terminal::TerminalSessionEvent;

/// A local PTY session bridged onto the same polling event API as SSH sessions.
pub struct LocalTerminalSession {
    inner: PtySession,
    events: Mutex<mpsc::Receiver<LocalTerminalEvent>>,
    closed: AtomicBool,
    pending_closed: AtomicBool,
}

impl fmt::Debug for LocalTerminalSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalTerminalSession")
            .field("process_id", &self.inner.process_id())
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

impl LocalTerminalSession {
    fn new(inner: PtySession, events: mpsc::Receiver<LocalTerminalEvent>) -> Self {
        Self {
            inner,
            events: Mutex::new(events),
            closed: AtomicBool::new(false),
            pending_closed: AtomicBool::new(false),
        }
    }

    pub fn process_id(&self) -> Option<u32> {
        self.inner.process_id()
    }

    pub fn send_input(&self, data: impl Into<Vec<u8>>) -> bool {
        if self.is_closed() {
            return false;
        }
        let mut data = data.into();
        let written = self.inner.write(&data).is_ok();
        data.zeroize();
        written
    }

    pub fn write(&self, bytes: &[u8]) -> Result<(), RuntimeError> {
        self.inner.write(bytes).map_err(map_local_error)
    }

    pub fn write_sensitive(&self, bytes: &mut [u8]) -> Result<(), RuntimeError> {
        self.inner.write_sensitive(bytes).map_err(map_local_error)
    }

    pub fn resize(&self, cols: u16, rows: u16) -> bool {
        if self.is_closed() {
            return false;
        }
        self.inner.resize(cols, rows).is_ok()
    }

    pub fn resize_checked(&self, cols: u16, rows: u16) -> Result<(), RuntimeError> {
        if self.is_closed() {
            return Err(RuntimeError::Internal("本地终端已关闭".to_owned()));
        }
        self.inner.resize(cols, rows).map_err(map_local_error)
    }

    pub fn size(&self) -> Result<(u16, u16), RuntimeError> {
        self.inner.size().map_err(map_local_error)
    }

    pub fn exit_status(&self) -> Option<LocalExitStatus> {
        self.inner.exit_status()
    }

    pub fn output_snapshot(&self) -> Vec<u8> {
        self.inner.output_snapshot()
    }

    pub fn clear_output(&self) {
        self.inner.clear_output();
    }

    pub fn kill(&self) -> Result<(), RuntimeError> {
        self.inner.kill().map_err(map_local_error)
    }

    pub fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.inner.close();
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub fn try_recv(&self) -> Option<TerminalSessionEvent> {
        if self.pending_closed.swap(false, Ordering::AcqRel) {
            self.closed.store(true, Ordering::Release);
            return Some(TerminalSessionEvent::Closed);
        }
        let mut events = self.events.lock().ok()?;
        match events.try_recv() {
            Ok(LocalTerminalEvent::Output(bytes)) => Some(TerminalSessionEvent::Data(bytes)),
            Ok(LocalTerminalEvent::Exit(status)) => {
                self.closed.store(true, Ordering::Release);
                self.pending_closed.store(true, Ordering::Release);
                Some(TerminalSessionEvent::Exited(status.code))
            }
            Err(mpsc::error::TryRecvError::Empty) => None,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                if self.closed.swap(true, Ordering::AcqRel) {
                    None
                } else {
                    Some(TerminalSessionEvent::Closed)
                }
            }
        }
    }

    pub fn drain(&self) -> Vec<TerminalSessionEvent> {
        std::iter::from_fn(|| self.try_recv()).collect()
    }
}

impl Drop for LocalTerminalSession {
    fn drop(&mut self) {
        self.close();
    }
}

pub fn detect_local_shell_spec() -> Result<LocalShellSpec, RuntimeError> {
    LocalShellSpec::detect().map_err(map_local_error)
}

pub fn open_local_terminal_session(
    spec: LocalShellSpec,
    cols: u16,
    rows: u16,
) -> Result<LocalTerminalSession, RuntimeError> {
    let spec = spec.with_size(cols, rows);
    spec.validate().map_err(map_local_error)?;
    let (session, events) =
        PtySession::spawn(spec, LocalTerminalOptions::default()).map_err(map_local_error)?;
    Ok(LocalTerminalSession::new(session, events))
}

impl NativeRuntime {
    pub async fn detect_local_shell(&self) -> Result<LocalShellSpec, RuntimeError> {
        detect_local_shell_spec()
    }

    pub fn detect_local_shell_blocking(&self) -> Result<LocalShellSpec, RuntimeError> {
        detect_local_shell_spec()
    }

    pub async fn open_local_terminal(
        &self,
        spec: LocalShellSpec,
        cols: u16,
        rows: u16,
    ) -> Result<LocalTerminalSession, RuntimeError> {
        open_local_terminal_session(spec, cols, rows)
    }

    pub fn open_local_terminal_blocking(
        &self,
        spec: LocalShellSpec,
        cols: u16,
        rows: u16,
    ) -> Result<LocalTerminalSession, RuntimeError> {
        browser_runtime()?.block_on(self.open_local_terminal(spec, cols, rows))
    }

    pub async fn write_local_terminal(
        &self,
        session: &LocalTerminalSession,
        mut data: Vec<u8>,
    ) -> Result<(), RuntimeError> {
        let result = session.write(&data);
        data.zeroize();
        result
    }

    pub fn write_local_terminal_blocking(
        &self,
        session: &LocalTerminalSession,
        data: Vec<u8>,
    ) -> Result<(), RuntimeError> {
        browser_runtime()?.block_on(self.write_local_terminal(session, data))
    }

    pub async fn resize_local_terminal(
        &self,
        session: &LocalTerminalSession,
        cols: u16,
        rows: u16,
    ) -> Result<(), RuntimeError> {
        session.resize_checked(cols, rows)
    }

    pub fn resize_local_terminal_blocking(
        &self,
        session: &LocalTerminalSession,
        cols: u16,
        rows: u16,
    ) -> Result<(), RuntimeError> {
        browser_runtime()?.block_on(self.resize_local_terminal(session, cols, rows))
    }

    pub async fn close_local_terminal(&self, session: &LocalTerminalSession) {
        session.close();
    }

    pub fn close_local_terminal_blocking(&self, session: &LocalTerminalSession) {
        session.close();
    }
}

fn map_local_error(error: LocalTerminalError) -> RuntimeError {
    match error {
        LocalTerminalError::InvalidSpec(message) => RuntimeError::InvalidArgument(message),
        LocalTerminalError::Closed => RuntimeError::Internal("本地终端已关闭".to_owned()),
        other => RuntimeError::Internal(format!("本地终端错误: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::runtime::RuntimePaths;

    fn runtime() -> (tempfile::TempDir, NativeRuntime) {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        (temp, runtime)
    }

    fn wait_for_events(
        session: &LocalTerminalSession,
        timeout: Duration,
    ) -> (String, Vec<TerminalSessionEvent>) {
        let started = Instant::now();
        let mut output = String::new();
        let mut events = Vec::new();
        let mut saw_closed = false;
        while started.elapsed() < timeout {
            for event in session.drain() {
                match &event {
                    TerminalSessionEvent::Data(bytes) => {
                        output.push_str(&String::from_utf8_lossy(bytes));
                    }
                    TerminalSessionEvent::Exited(_) => {}
                    TerminalSessionEvent::Closed => saw_closed = true,
                    TerminalSessionEvent::Connected | TerminalSessionEvent::Error(_) => {}
                }
                events.push(event);
            }
            if saw_closed {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(saw_closed, "local terminal did not emit Closed");
        (output, events)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn native_runtime_local_terminal_async_wrappers_run_resize_and_close() {
        let (_temp, runtime) = runtime();
        let detected = runtime.detect_local_shell().await.expect("detect shell");
        assert!(detected.validate().is_ok());
        let session = runtime
            .open_local_terminal(LocalShellSpec::new("/bin/sh"), 80, 24)
            .await
            .expect("open local shell");
        runtime
            .write_local_terminal(&session, b"printf 'async-local-ok\\n'\r".to_vec())
            .await
            .expect("write local input");
        runtime
            .resize_local_terminal(&session, 96, 28)
            .await
            .expect("resize local terminal");
        runtime
            .write_local_terminal(&session, b"exit 7\r".to_vec())
            .await
            .expect("exit local shell");
        let (output, events) = wait_for_events(&session, Duration::from_secs(5));
        assert!(output.contains("async-local-ok"), "{output:?}");
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TerminalSessionEvent::Exited(Some(7)))),
            "{events:?}"
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TerminalSessionEvent::Closed))
        );
        runtime.close_local_terminal(&session).await;
        assert!(session.is_closed());
    }

    #[cfg(unix)]
    #[test]
    fn native_runtime_local_terminal_blocking_wrappers_run_and_close() {
        let (_temp, runtime) = runtime();
        let detected = runtime.detect_local_shell_blocking().expect("detect shell");
        assert!(detected.validate().is_ok());
        let session = runtime
            .open_local_terminal_blocking(LocalShellSpec::new("/bin/sh"), 80, 24)
            .expect("open local shell");
        runtime
            .write_local_terminal_blocking(&session, b"printf 'blocking-local-ok\\n'\r".to_vec())
            .expect("write local input");
        let started = Instant::now();
        let mut output = String::new();
        while started.elapsed() < Duration::from_secs(5) {
            for event in session.drain() {
                if let TerminalSessionEvent::Data(bytes) = event {
                    output.push_str(&String::from_utf8_lossy(&bytes));
                }
            }
            if output.contains("blocking-local-ok") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(output.contains("blocking-local-ok"), "{output:?}");
        runtime
            .resize_local_terminal_blocking(&session, 100, 30)
            .expect("resize local terminal");
        assert_eq!(session.size().expect("size"), (100, 30));
        runtime.close_local_terminal_blocking(&session);
        assert!(session.is_closed());
        assert!(session.process_id().is_some());
        assert!(
            session
                .output_snapshot()
                .windows(b"blocking-local-ok".len())
                .any(|window| { window == b"blocking-local-ok" })
        );
    }

    #[cfg(unix)]
    #[test]
    fn local_terminal_errors_never_echo_sensitive_env_values() {
        let (_temp, runtime) = runtime();
        let spec =
            LocalShellSpec::new("/bin/sh").with_env("API_TOKEN", "super-secret-value\nsecond-line");
        let error = runtime
            .open_local_terminal_blocking(spec, 80, 24)
            .expect_err("invalid env must fail");
        let message = format!("{} {error}", error.code());
        assert!(message.contains("API_TOKEN"), "{message}");
        assert!(!message.contains("super-secret-value"), "{message}");
    }
}

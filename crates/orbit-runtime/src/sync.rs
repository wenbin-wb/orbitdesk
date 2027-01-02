use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use futures::executor::block_on;
use orbit_core::ports::NodeRepository as _;
use orbit_domain::{
    Machine, MachineId, MachineInput, NoteFolderId, NoteId, NoteInput, NoteQuery, NoteUpdate,
    SecretString,
};
use orbit_sync::{
    BackupPruneReport, BackupRetentionPolicy, CnbClient, CnbConfig, GitHubGistClient,
    GitHubGistConfig, GitLabClient, GitLabConfig, GiteaClient, GiteaConfig, GiteeClient,
    GiteeConfig, ManagedBackupFile, MergeError, PushCondition, RemoteSyncError, S3Client, S3Config,
    SyncConflict, SyncDocument, SyncEnvelope, SyncProvider, SyncRecord, SyncRunError, SyncScopes,
    WebDavClient, WebDavConfig, decrypt_sync_document, encrypt_sync_document, list_managed_backups,
    prune_managed_backups, suggested_backup_name, sync_once, validate_managed_backup_file,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::browser::browser_runtime;
use crate::error::RuntimeError;
use crate::{NativeBackupRestore, NativeRuntime};

const SYNC_TARGETS_SETTING_KEY: &str = "sync.targetsEnc";
const SYNC_DEVICE_SETTING_KEY: &str = "sync.deviceId";
const MANAGED_BACKUP_POLICY_SETTING_KEY: &str = "backup.retention";
const MAX_SYNC_PASSPHRASE_CHARS: usize = 128;
const MAX_SYNC_NAME_CHARS: usize = 128;
const MIN_SYNC_INTERVAL_MINUTES: u32 = 5;
const MAX_SYNC_INTERVAL_MINUTES: u32 = 10_080;
const MAX_CONFLICT_SUMMARY_TEXT_CHARS: usize = 128;
const DEFAULT_SYNC_SCHEDULER_MAX_ATTEMPTS: u8 = 3;
const DEFAULT_SYNC_SCHEDULER_BASE_BACKOFF_MS: i64 = 30_000;
const DEFAULT_SYNC_SCHEDULER_MAX_BACKOFF_MS: i64 = 15 * 60_000;
const SCHEDULER_IDLE_WAIT_MS: u64 = 30_000;

pub type ManagedBackupPolicy = BackupRetentionPolicy;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncProviderKind {
    WebDav,
    GitHubGist,
    Gitea,
    #[serde(rename = "gitlab", alias = "git_lab")]
    GitLab,
    Gitee,
    Cnb,
    S3,
}

impl SyncProviderKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WebDav => "webdav",
            Self::GitHubGist => "github_gist",
            Self::Gitea => "gitea",
            Self::GitLab => "gitlab",
            Self::Gitee => "gitee",
            Self::Cnb => "cnb",
            Self::S3 => "s3",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::WebDav => "WebDAV",
            Self::GitHubGist => "GitHub Gist",
            Self::Gitea => "Gitea",
            Self::GitLab => "GitLab",
            Self::Gitee => "Gitee",
            Self::Cnb => "CNB",
            Self::S3 => "S3 兼容",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SyncProviderConfig {
    WebDav {
        endpoint: String,
        #[serde(default)]
        username: Option<String>,
        #[serde(default)]
        password: Option<String>,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default = "default_timeout")]
        timeout_secs: u64,
    },
    GitHubGist {
        token: String,
        #[serde(default)]
        gist_id: Option<String>,
        filename: String,
        #[serde(default = "default_gist_api_base")]
        api_base: String,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default = "default_timeout")]
        timeout_secs: u64,
    },
    Gitea {
        endpoint: String,
        token: String,
        owner: String,
        repo: String,
        file_path: String,
        #[serde(default = "default_git_branch")]
        branch: String,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default = "default_timeout")]
        timeout_secs: u64,
    },
    #[serde(rename = "gitlab", alias = "git_lab")]
    GitLab {
        endpoint: String,
        token: String,
        project: String,
        file_path: String,
        #[serde(default = "default_git_branch")]
        branch: String,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default = "default_timeout")]
        timeout_secs: u64,
    },
    Gitee {
        endpoint: String,
        token: String,
        owner: String,
        repo: String,
        file_path: String,
        #[serde(default = "default_git_branch")]
        branch: String,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default = "default_timeout")]
        timeout_secs: u64,
    },
    #[serde(rename = "cnb")]
    Cnb {
        endpoint: String,
        token: String,
        project: String,
        file_path: String,
        #[serde(default = "default_git_branch")]
        branch: String,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default = "default_timeout")]
        timeout_secs: u64,
    },
    S3 {
        endpoint: String,
        region: String,
        bucket: String,
        key: String,
        access_key: String,
        secret_key: String,
        #[serde(default)]
        path_style: bool,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default = "default_timeout")]
        timeout_secs: u64,
    },
}

fn default_timeout() -> u64 {
    30
}

fn default_gist_api_base() -> String {
    "https://api.github.com".to_owned()
}

fn default_git_branch() -> String {
    "main".to_owned()
}

impl fmt::Debug for SyncProviderConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WebDav {
                endpoint,
                username,
                allow_insecure_http,
                timeout_secs,
                ..
            } => formatter
                .debug_struct("WebDav")
                .field("endpoint", endpoint)
                .field("username", username)
                .field("password", &"[REDACTED]")
                .field("allow_insecure_http", allow_insecure_http)
                .field("timeout_secs", timeout_secs)
                .finish(),
            Self::GitHubGist {
                gist_id,
                filename,
                api_base,
                allow_insecure_http,
                timeout_secs,
                ..
            } => formatter
                .debug_struct("GitHubGist")
                .field("token", &"[REDACTED]")
                .field("gist_id", gist_id)
                .field("filename", filename)
                .field("api_base", api_base)
                .field("allow_insecure_http", allow_insecure_http)
                .field("timeout_secs", timeout_secs)
                .finish(),
            Self::Gitea {
                endpoint,
                owner,
                repo,
                file_path,
                branch,
                allow_insecure_http,
                timeout_secs,
                ..
            } => formatter
                .debug_struct("Gitea")
                .field("endpoint", endpoint)
                .field("token", &"[REDACTED]")
                .field("owner", owner)
                .field("repo", repo)
                .field("file_path", file_path)
                .field("branch", branch)
                .field("allow_insecure_http", allow_insecure_http)
                .field("timeout_secs", timeout_secs)
                .finish(),
            Self::GitLab {
                endpoint,
                project,
                file_path,
                branch,
                allow_insecure_http,
                timeout_secs,
                ..
            } => formatter
                .debug_struct("GitLab")
                .field("endpoint", endpoint)
                .field("token", &"[REDACTED]")
                .field("project", project)
                .field("file_path", file_path)
                .field("branch", branch)
                .field("allow_insecure_http", allow_insecure_http)
                .field("timeout_secs", timeout_secs)
                .finish(),
            Self::Gitee {
                endpoint,
                owner,
                repo,
                file_path,
                branch,
                allow_insecure_http,
                timeout_secs,
                ..
            } => formatter
                .debug_struct("Gitee")
                .field("endpoint", endpoint)
                .field("token", &"[REDACTED]")
                .field("owner", owner)
                .field("repo", repo)
                .field("file_path", file_path)
                .field("branch", branch)
                .field("allow_insecure_http", allow_insecure_http)
                .field("timeout_secs", timeout_secs)
                .finish(),
            Self::Cnb {
                endpoint,
                project,
                file_path,
                branch,
                allow_insecure_http,
                timeout_secs,
                ..
            } => formatter
                .debug_struct("Cnb")
                .field("endpoint", endpoint)
                .field("token", &"[REDACTED]")
                .field("project", project)
                .field("file_path", file_path)
                .field("branch", branch)
                .field("allow_insecure_http", allow_insecure_http)
                .field("timeout_secs", timeout_secs)
                .finish(),
            Self::S3 {
                endpoint,
                region,
                bucket,
                key,
                path_style,
                allow_insecure_http,
                timeout_secs,
                ..
            } => formatter
                .debug_struct("S3")
                .field("endpoint", endpoint)
                .field("region", region)
                .field("bucket", bucket)
                .field("key", key)
                .field("access_key", &"[REDACTED]")
                .field("secret_key", &"[REDACTED]")
                .field("path_style", path_style)
                .field("allow_insecure_http", allow_insecure_http)
                .field("timeout_secs", timeout_secs)
                .finish(),
        }
    }
}

impl SyncProviderConfig {
    pub const fn kind(&self) -> SyncProviderKind {
        match self {
            Self::WebDav { .. } => SyncProviderKind::WebDav,
            Self::GitHubGist { .. } => SyncProviderKind::GitHubGist,
            Self::Gitea { .. } => SyncProviderKind::Gitea,
            Self::GitLab { .. } => SyncProviderKind::GitLab,
            Self::Gitee { .. } => SyncProviderKind::Gitee,
            Self::Cnb { .. } => SyncProviderKind::Cnb,
            Self::S3 { .. } => SyncProviderKind::S3,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncMode {
    #[default]
    Bidirectional,
    PullOnly,
    PushOnly,
}

impl SyncMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Bidirectional => "双向同步",
            Self::PullOnly => "仅拉取",
            Self::PushOnly => "仅上传",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncConflictWinner {
    Local,
    Remote,
}

impl SyncConflictWinner {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Local => "本地版本胜出",
            Self::Remote => "远端版本胜出",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncConflictSummary {
    pub collection: String,
    pub id: String,
    pub winner: SyncConflictWinner,
    pub resolved_at_ms: i64,
    pub kept_at_ms: i64,
    pub rejected_at_ms: i64,
}

impl SyncConflictSummary {
    pub fn collection(&self) -> &str {
        &self.collection
    }

    pub fn record_id(&self) -> &str {
        &self.id
    }

    pub fn winner_label(&self) -> &'static str {
        self.winner.label()
    }

    pub fn summary_line(&self) -> String {
        format!(
            "{} / {} · {} · 保留于 {} · 丢弃于 {}",
            self.collection,
            self.id,
            self.winner.label(),
            self.kept_at_ms,
            self.rejected_at_ms
        )
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncTargetConfig {
    pub id: String,
    pub name: String,
    pub provider: SyncProviderConfig,
    pub passphrase: String,
    #[serde(default)]
    pub mode: SyncMode,
    #[serde(default = "SyncScopes::safe_default")]
    pub scopes: SyncScopes,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub interval_minutes: Option<u32>,
    #[serde(default)]
    pub last_synced_at: Option<i64>,
    #[serde(default)]
    pub last_result: Option<String>,
    #[serde(default)]
    pub last_conflicts: Option<u32>,
    #[serde(default)]
    pub last_conflict_details: Vec<SyncConflictSummary>,
}

fn default_enabled() -> bool {
    true
}

impl fmt::Debug for SyncTargetConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SyncTargetConfig")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("provider", &self.provider)
            .field("passphrase", &"[REDACTED]")
            .field("mode", &self.mode)
            .field("scopes", &self.scopes)
            .field("enabled", &self.enabled)
            .field("interval_minutes", &self.interval_minutes)
            .field("last_synced_at", &self.last_synced_at)
            .field("last_result", &self.last_result)
            .field("last_conflicts", &self.last_conflicts)
            .field("last_conflict_details", &self.last_conflict_details.len())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncApplyReport {
    pub machines: usize,
    pub note_folders: usize,
    pub notes: usize,
    pub settings_applied: bool,
    pub snippets_applied: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SyncRunResult {
    pub target_id: String,
    pub mode: SyncMode,
    pub pulled: bool,
    pub pushed: bool,
    pub conflicts: Vec<SyncConflict>,
    pub attempts: u8,
    pub remote_id: Option<String>,
    pub applied: SyncApplyReport,
    pub completed_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncSchedulerOptions {
    pub max_attempts: u8,
    pub base_backoff_ms: i64,
    pub max_backoff_ms: i64,
}

impl Default for SyncSchedulerOptions {
    fn default() -> Self {
        Self {
            max_attempts: DEFAULT_SYNC_SCHEDULER_MAX_ATTEMPTS,
            base_backoff_ms: DEFAULT_SYNC_SCHEDULER_BASE_BACKOFF_MS,
            max_backoff_ms: DEFAULT_SYNC_SCHEDULER_MAX_BACKOFF_MS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncScheduleStatus {
    pub target_id: String,
    pub enabled: bool,
    pub interval_minutes: Option<u32>,
    pub running: bool,
    pub consecutive_failures: u8,
    pub retry_exhausted: bool,
    pub next_run_at_ms: Option<i64>,
    pub last_run_at_ms: Option<i64>,
    pub last_error_code: Option<String>,
    pub stopped: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SyncSchedulerAttempt {
    pub target_id: String,
    pub result: Result<SyncRunResult, String>,
    pub next_run_at_ms: Option<i64>,
}

impl SyncSchedulerAttempt {
    pub fn error_code(&self) -> Option<&str> {
        self.result.as_ref().err().map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncSchedulerError {
    #[error("同步调度器已停止")]
    Stopped,
    #[error("同步调度目标不存在")]
    UnknownTarget,
    #[error("同步调度目标已暂停")]
    Disabled,
    #[error("同步目标正在执行")]
    Busy,
}

struct ScheduledTarget {
    config: SyncTargetConfig,
    next_run_at_ms: Option<i64>,
    running: bool,
    consecutive_failures: u8,
    retry_exhausted: bool,
    last_run_at_ms: Option<i64>,
    last_error_code: Option<String>,
}

#[derive(Default)]
struct SchedulerState {
    targets: BTreeMap<String, ScheduledTarget>,
    stopped: bool,
    revision: u64,
}

struct SchedulerShared {
    state: Mutex<SchedulerState>,
    wake: Condvar,
    options: SyncSchedulerOptions,
}

#[derive(Clone)]
pub struct SyncScheduler {
    shared: Arc<SchedulerShared>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl fmt::Debug for SyncScheduler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SyncScheduler")
            .field("options", &self.shared.options)
            .field("scheduled_targets", &self.scheduled_target_count())
            .field("stopped", &self.is_stopped())
            .finish()
    }
}

pub struct SyncSchedulerHandle {
    scheduler: SyncScheduler,
    thread: Option<JoinHandle<()>>,
}

impl SyncSchedulerHandle {
    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.scheduler.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for SyncSchedulerHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

impl Default for SyncScheduler {
    fn default() -> Self {
        Self::new_unchecked(SyncSchedulerOptions::default(), Arc::new(now_ms))
    }
}

impl SyncScheduler {
    pub fn new(options: SyncSchedulerOptions) -> Result<Self, RuntimeError> {
        Self::with_clock(options, now_ms)
    }

    pub fn with_clock<F>(options: SyncSchedulerOptions, clock: F) -> Result<Self, RuntimeError>
    where
        F: Fn() -> i64 + Send + Sync + 'static,
    {
        validate_scheduler_options(options)?;
        Ok(Self::new_unchecked(options, Arc::new(clock)))
    }

    fn new_unchecked(
        options: SyncSchedulerOptions,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self {
            shared: Arc::new(SchedulerShared {
                state: Mutex::new(SchedulerState::default()),
                wake: Condvar::new(),
                options,
            }),
            clock,
        }
    }

    pub fn replace_targets(&self, targets: &[SyncTargetConfig]) {
        let now = (self.clock)();
        let mut state = lock_scheduler(&self.shared);
        if state.stopped {
            return;
        }
        let previous = std::mem::take(&mut state.targets);
        for target in targets {
            insert_scheduled_target(&mut state.targets, previous.get(&target.id), target, now);
        }
        bump_scheduler_revision(&self.shared, &mut state);
    }

    pub fn upsert_target(&self, target: &SyncTargetConfig) {
        let now = (self.clock)();
        let mut state = lock_scheduler(&self.shared);
        if state.stopped {
            return;
        }
        let previous = state.targets.remove(&target.id);
        insert_scheduled_target(&mut state.targets, previous.as_ref(), target, now);
        bump_scheduler_revision(&self.shared, &mut state);
    }

    pub fn remove_target(&self, target_id: &str) {
        let mut state = lock_scheduler(&self.shared);
        if state.targets.remove(target_id).is_some() {
            bump_scheduler_revision(&self.shared, &mut state);
        }
    }

    pub fn target_status(&self, target_id: &str) -> Option<SyncScheduleStatus> {
        let state = lock_scheduler(&self.shared);
        state
            .targets
            .get(target_id)
            .map(|target| schedule_status(target_id, target, state.stopped))
    }

    pub fn statuses(&self) -> Vec<SyncScheduleStatus> {
        let state = lock_scheduler(&self.shared);
        state
            .targets
            .iter()
            .map(|(target_id, target)| schedule_status(target_id, target, state.stopped))
            .collect()
    }

    pub fn due_target_ids(&self) -> Vec<String> {
        let now = (self.clock)();
        let state = lock_scheduler(&self.shared);
        if state.stopped {
            return Vec::new();
        }
        let mut due = state
            .targets
            .iter()
            .filter(|(_, target)| {
                !target.running
                    && target.config.enabled
                    && target
                        .next_run_at_ms
                        .is_some_and(|next_run| next_run <= now)
            })
            .map(|(target_id, target)| (target.next_run_at_ms, target_id.clone()))
            .collect::<Vec<_>>();
        due.sort();
        due.into_iter().map(|(_, target_id)| target_id).collect()
    }

    pub fn next_wake_delay_ms(&self) -> Option<i64> {
        let now = (self.clock)();
        let state = lock_scheduler(&self.shared);
        if state.stopped {
            return None;
        }
        state
            .targets
            .values()
            .filter(|target| !target.running)
            .filter_map(|target| target.next_run_at_ms)
            .min()
            .map(|next_run| next_run.saturating_sub(now).max(0))
    }

    pub fn run_due_once<F>(&self, mut callback: F) -> Vec<SyncSchedulerAttempt>
    where
        F: FnMut(&SyncTargetConfig) -> Result<SyncRunResult, RuntimeError>,
    {
        let target_ids = self.due_target_ids();
        let mut attempts = Vec::with_capacity(target_ids.len());
        for target_id in target_ids {
            match self.run_target_now(&target_id, |target| callback(target)) {
                Ok(result) => {
                    let next_run_at_ms = self
                        .target_status(&target_id)
                        .and_then(|status| status.next_run_at_ms);
                    let result = result.map_err(|error| error.code().to_owned());
                    attempts.push(SyncSchedulerAttempt {
                        target_id,
                        result,
                        next_run_at_ms,
                    });
                }
                Err(
                    SyncSchedulerError::Busy
                    | SyncSchedulerError::Disabled
                    | SyncSchedulerError::Stopped
                    | SyncSchedulerError::UnknownTarget,
                ) => {}
            }
        }
        attempts
    }

    pub fn run_target_now<F>(
        &self,
        target_id: &str,
        callback: F,
    ) -> Result<Result<SyncRunResult, RuntimeError>, SyncSchedulerError>
    where
        F: FnOnce(&SyncTargetConfig) -> Result<SyncRunResult, RuntimeError>,
    {
        let target = self.claim_target(target_id)?;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(&target))) {
            Ok(result) => {
                self.finish_claim(target_id, &result);
                Ok(result)
            }
            Err(payload) => {
                let aborted = Err(RuntimeError::Internal("同步回调异常终止".to_owned()));
                self.finish_claim(target_id, &aborted);
                std::panic::resume_unwind(payload);
            }
        }
    }

    pub fn cancel(&self) {
        let mut state = lock_scheduler(&self.shared);
        state.stopped = true;
        for target in state.targets.values_mut() {
            target.next_run_at_ms = None;
        }
        bump_scheduler_revision(&self.shared, &mut state);
    }

    pub fn is_stopped(&self) -> bool {
        lock_scheduler(&self.shared).stopped
    }

    pub fn spawn_background<F>(&self, callback: F) -> Result<SyncSchedulerHandle, RuntimeError>
    where
        F: Fn(&SyncTargetConfig) -> Result<SyncRunResult, RuntimeError> + Send + Sync + 'static,
    {
        let scheduler = self.clone();
        let thread = std::thread::Builder::new()
            .name("orbitdesk-sync-scheduler".to_owned())
            .spawn(move || {
                loop {
                    if scheduler.is_stopped() {
                        break;
                    }
                    if !scheduler.run_due_once(&callback).is_empty() {
                        continue;
                    }
                    let revision = {
                        let state = lock_scheduler(&scheduler.shared);
                        if state.stopped {
                            break;
                        }
                        state.revision
                    };
                    let wait_ms = scheduler
                        .next_wake_delay_ms()
                        .map(|delay| delay.clamp(1, SCHEDULER_IDLE_WAIT_MS as i64) as u64)
                        .unwrap_or(SCHEDULER_IDLE_WAIT_MS);
                    let state = lock_scheduler(&scheduler.shared);
                    if state.stopped || state.revision != revision {
                        continue;
                    }
                    let _ = scheduler
                        .shared
                        .wake
                        .wait_timeout(state, std::time::Duration::from_millis(wait_ms));
                }
            })
            .map_err(|_| RuntimeError::Internal("无法启动同步调度线程".to_owned()))?;
        Ok(SyncSchedulerHandle {
            scheduler: self.clone(),
            thread: Some(thread),
        })
    }

    fn scheduled_target_count(&self) -> usize {
        lock_scheduler(&self.shared).targets.len()
    }

    fn claim_target(&self, target_id: &str) -> Result<SyncTargetConfig, SyncSchedulerError> {
        let mut state = lock_scheduler(&self.shared);
        if state.stopped {
            return Err(SyncSchedulerError::Stopped);
        }
        let target = state
            .targets
            .get_mut(target_id)
            .ok_or(SyncSchedulerError::UnknownTarget)?;
        if !target.config.enabled {
            return Err(SyncSchedulerError::Disabled);
        }
        if target.running {
            return Err(SyncSchedulerError::Busy);
        }
        target.running = true;
        target.next_run_at_ms = None;
        let config = target.config.clone();
        bump_scheduler_revision(&self.shared, &mut state);
        Ok(config)
    }

    fn finish_claim(&self, target_id: &str, result: &Result<SyncRunResult, RuntimeError>) {
        let completed_at_ms = (self.clock)();
        let mut state = lock_scheduler(&self.shared);
        let outcome = match result {
            Ok(_) => AttemptCompletion::Success,
            Err(error) => AttemptCompletion::Failure(Some(error.code().to_owned())),
        };
        finalize_scheduled_attempt(
            &mut state,
            self.shared.options,
            target_id,
            outcome,
            completed_at_ms,
        );
        bump_scheduler_revision(&self.shared, &mut state);
    }
}

enum AttemptCompletion {
    Success,
    Failure(Option<String>),
}

fn validate_scheduler_options(options: SyncSchedulerOptions) -> Result<(), RuntimeError> {
    if !(1..=10).contains(&options.max_attempts)
        || options.base_backoff_ms < 1
        || options.max_backoff_ms < options.base_backoff_ms
        || options.max_backoff_ms > 86_400_000
    {
        return Err(RuntimeError::InvalidArgument(
            "同步调度器重试参数无效".to_owned(),
        ));
    }
    Ok(())
}

fn lock_scheduler(shared: &SchedulerShared) -> std::sync::MutexGuard<'_, SchedulerState> {
    shared
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn bump_scheduler_revision(shared: &SchedulerShared, state: &mut SchedulerState) {
    state.revision = state.revision.wrapping_add(1);
    shared.wake.notify_all();
}

fn insert_scheduled_target(
    targets: &mut BTreeMap<String, ScheduledTarget>,
    previous: Option<&ScheduledTarget>,
    config: &SyncTargetConfig,
    now_ms: i64,
) {
    let same_schedule = previous.is_some_and(|previous| {
        previous.config.enabled == config.enabled
            && previous.config.interval_minutes == config.interval_minutes
    });
    if same_schedule {
        let previous = previous.expect("checked previous schedule");
        targets.insert(
            config.id.clone(),
            ScheduledTarget {
                config: config.clone(),
                next_run_at_ms: previous.next_run_at_ms,
                running: previous.running,
                consecutive_failures: previous.consecutive_failures,
                retry_exhausted: previous.retry_exhausted,
                last_run_at_ms: previous.last_run_at_ms,
                last_error_code: previous.last_error_code.clone(),
            },
        );
    } else {
        let running = previous.is_some_and(|previous| previous.running);
        targets.insert(
            config.id.clone(),
            ScheduledTarget {
                config: config.clone(),
                next_run_at_ms: initial_next_run_at_ms(config, now_ms),
                running,
                consecutive_failures: 0,
                retry_exhausted: false,
                last_run_at_ms: previous.and_then(|previous| previous.last_run_at_ms),
                last_error_code: None,
            },
        );
    }
}

fn initial_next_run_at_ms(target: &SyncTargetConfig, now_ms: i64) -> Option<i64> {
    if !target.enabled {
        return None;
    }
    let interval_minutes = target.interval_minutes?;
    let interval_ms = i64::from(interval_minutes).saturating_mul(60_000);
    Some(target.last_synced_at.map_or_else(
        || now_ms.saturating_add(interval_ms),
        |last| last.saturating_add(interval_ms),
    ))
}

fn schedule_status(target_id: &str, target: &ScheduledTarget, stopped: bool) -> SyncScheduleStatus {
    SyncScheduleStatus {
        target_id: target_id.to_owned(),
        enabled: target.config.enabled,
        interval_minutes: target.config.interval_minutes,
        running: target.running,
        consecutive_failures: target.consecutive_failures,
        retry_exhausted: target.retry_exhausted,
        next_run_at_ms: target.next_run_at_ms,
        last_run_at_ms: target.last_run_at_ms,
        last_error_code: target.last_error_code.clone(),
        stopped,
    }
}

fn finalize_scheduled_attempt(
    state: &mut SchedulerState,
    options: SyncSchedulerOptions,
    target_id: &str,
    outcome: AttemptCompletion,
    completed_at_ms: i64,
) {
    let Some(target) = state.targets.get_mut(target_id) else {
        return;
    };
    target.running = false;
    target.last_run_at_ms = Some(completed_at_ms);
    if state.stopped {
        target.next_run_at_ms = None;
        return;
    }
    let interval_ms = target
        .config
        .interval_minutes
        .filter(|_| target.config.enabled)
        .map(|minutes| i64::from(minutes).saturating_mul(60_000));
    match outcome {
        AttemptCompletion::Success => {
            target.consecutive_failures = 0;
            target.retry_exhausted = false;
            target.last_error_code = None;
            target.next_run_at_ms =
                interval_ms.map(|interval| completed_at_ms.saturating_add(interval));
        }
        AttemptCompletion::Failure(error_code) => {
            let failures = target
                .consecutive_failures
                .saturating_add(1)
                .min(options.max_attempts);
            target.consecutive_failures = failures;
            target.last_error_code = Some(error_code.unwrap_or_else(|| "SYNC_FAILED".to_owned()));
            if failures < options.max_attempts
                && let Some(interval) = interval_ms
            {
                let delay = scheduler_backoff_ms(options, failures).min(interval);
                target.retry_exhausted = false;
                target.next_run_at_ms = Some(completed_at_ms.saturating_add(delay));
            } else {
                target.retry_exhausted = true;
                target.next_run_at_ms =
                    interval_ms.map(|interval| completed_at_ms.saturating_add(interval));
            }
        }
    }
}

fn scheduler_backoff_ms(options: SyncSchedulerOptions, failure_count: u8) -> i64 {
    let exponent = u32::from(failure_count.saturating_sub(1)).min(30);
    options
        .base_backoff_ms
        .saturating_mul(1_i64 << exponent)
        .min(options.max_backoff_ms)
}

impl SyncTargetConfig {
    fn validate(&self) -> Result<(), RuntimeError> {
        if self.id.trim().is_empty()
            || self.id.len() > 128
            || self
                .id
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
        {
            return Err(RuntimeError::InvalidArgument(
                "同步目标 ID 格式无效".to_owned(),
            ));
        }
        if self.name.trim().is_empty()
            || self.name.chars().count() > MAX_SYNC_NAME_CHARS
            || self.name.chars().any(char::is_control)
        {
            return Err(RuntimeError::InvalidArgument(
                "同步目标名称格式无效".to_owned(),
            ));
        }
        let passphrase_len = self.passphrase.chars().count();
        if !(8..=MAX_SYNC_PASSPHRASE_CHARS).contains(&passphrase_len)
            || self.passphrase.chars().any(char::is_control)
        {
            return Err(RuntimeError::InvalidArgument(
                "同步口令必须在 8-128 个字符之间".to_owned(),
            ));
        }
        if self.scopes.enabled_collections().is_empty() {
            return Err(RuntimeError::InvalidArgument(
                "至少选择一个同步范围".to_owned(),
            ));
        }
        if let Some(interval_minutes) = self.interval_minutes
            && !(MIN_SYNC_INTERVAL_MINUTES..=MAX_SYNC_INTERVAL_MINUTES).contains(&interval_minutes)
        {
            return Err(RuntimeError::InvalidArgument(format!(
                "自动同步周期必须在 {MIN_SYNC_INTERVAL_MINUTES}-{MAX_SYNC_INTERVAL_MINUTES} 分钟之间"
            )));
        }
        let _ = build_sync_provider(&self.provider)?;
        Ok(())
    }

    pub const fn provider_kind(&self) -> SyncProviderKind {
        self.provider.kind()
    }
}

impl NativeRuntime {
    pub fn list_sync_targets_blocking(&self) -> Result<Vec<SyncTargetConfig>, RuntimeError> {
        self.load_sync_targets()
    }

    pub async fn list_sync_targets(&self) -> Result<Vec<SyncTargetConfig>, RuntimeError> {
        self.load_sync_targets()
    }

    pub fn save_sync_target_blocking(
        &self,
        mut config: SyncTargetConfig,
    ) -> Result<Vec<SyncTargetConfig>, RuntimeError> {
        let mut targets = self.load_sync_targets()?;
        let now = now_ms();
        if config.id.trim().is_empty() {
            let base = format!("sync-{now}");
            config.id = base.clone();
            let mut suffix = 0_u32;
            while targets.iter().any(|target| target.id == config.id) {
                suffix = suffix.saturating_add(1);
                config.id = format!("{base}-{suffix}");
            }
        }
        config.name = config.name.trim().to_owned();
        if let Some(existing) = targets.iter().find(|target| target.id == config.id) {
            if config.last_synced_at.is_none() {
                config.last_synced_at = existing.last_synced_at;
            }
            if config.last_result.is_none() {
                config.last_result = existing.last_result.clone();
            }
            if config.last_conflicts.is_none() {
                config.last_conflicts = existing.last_conflicts;
            }
            if config.last_conflict_details.is_empty() {
                config.last_conflict_details = existing.last_conflict_details.clone();
            }
        }
        config.validate()?;
        if let Some(existing) = targets.iter_mut().find(|target| target.id == config.id) {
            *existing = config;
        } else {
            targets.push(config);
        }
        self.store_sync_targets(&targets)?;
        Ok(targets)
    }

    pub async fn save_sync_target(
        &self,
        config: SyncTargetConfig,
    ) -> Result<Vec<SyncTargetConfig>, RuntimeError> {
        self.save_sync_target_blocking(config)
    }

    pub fn delete_sync_target_blocking(
        &self,
        target_id: &str,
    ) -> Result<Vec<SyncTargetConfig>, RuntimeError> {
        let target_id = target_id.trim();
        let mut targets = self.load_sync_targets()?;
        let before = targets.len();
        targets.retain(|target| target.id != target_id);
        if targets.len() == before {
            return Err(RuntimeError::InvalidArgument("同步目标不存在".to_owned()));
        }
        self.store_sync_targets(&targets)?;
        Ok(targets)
    }

    pub async fn delete_sync_target(
        &self,
        target_id: &str,
    ) -> Result<Vec<SyncTargetConfig>, RuntimeError> {
        self.delete_sync_target_blocking(target_id)
    }

    pub fn test_sync_target_blocking(&self, config: &SyncTargetConfig) -> Result<(), RuntimeError> {
        config.validate()?;
        let provider = build_sync_provider(&config.provider)?;
        browser_runtime()?
            .block_on(provider.test_connection())
            .map_err(map_remote_sync_error)
    }

    pub async fn test_sync_target(&self, config: &SyncTargetConfig) -> Result<(), RuntimeError> {
        config.validate()?;
        let provider = build_sync_provider(&config.provider)?;
        provider
            .test_connection()
            .await
            .map_err(map_remote_sync_error)
    }

    pub fn sync_target_blocking(&self, target_id: &str) -> Result<SyncRunResult, RuntimeError> {
        browser_runtime()?.block_on(self.sync_target(target_id))
    }

    pub async fn sync_target(&self, target_id: &str) -> Result<SyncRunResult, RuntimeError> {
        let targets = self.load_sync_targets()?;
        let target = targets
            .iter()
            .find(|target| target.id == target_id)
            .cloned()
            .ok_or_else(|| RuntimeError::InvalidArgument("同步目标不存在".to_owned()))?;
        target.validate()?;
        let provider = build_sync_provider(&target.provider)?;
        let local = self.build_sync_document_blocking(&target.scopes)?;
        let now = now_ms();
        let outcome = match target.mode {
            SyncMode::Bidirectional => {
                let outcome = sync_once(provider.as_ref(), &local, &target.passphrase, now)
                    .await
                    .map_err(map_sync_run_error)?;
                let conflict_details =
                    summarize_sync_conflicts(&outcome.conflicts, &local, now_ms());
                let applied = self.apply_sync_document_blocking(&outcome.document)?;
                (
                    true,
                    outcome.pushed,
                    outcome.conflicts,
                    conflict_details,
                    outcome.attempts,
                    outcome.remote_id,
                    outcome.document,
                    applied,
                )
            }
            SyncMode::PullOnly => {
                let remote = provider.pull().await.map_err(map_remote_sync_error)?;
                let (document, conflicts, conflict_details, remote_id) = if let Some(remote) =
                    remote
                {
                    let envelope: SyncEnvelope =
                        serde_json::from_slice(&remote.bytes).map_err(|_| {
                            RuntimeError::InvalidArgument("远端同步数据格式无效".to_owned())
                        })?;
                    let remote_document = decrypt_sync_document(&envelope, &target.passphrase)
                        .map_err(|error| {
                            RuntimeError::InvalidArgument(format!("远端同步数据无法解密: {error}"))
                        })?;
                    let merged = local.merge(&remote_document, now);
                    let conflict_details =
                        summarize_sync_conflicts(&merged.conflicts, &local, now_ms());
                    (
                        merged.merged,
                        merged.conflicts,
                        conflict_details,
                        remote.remote_id,
                    )
                } else {
                    (local.clone(), Vec::new(), Vec::new(), None)
                };
                let applied = self.apply_sync_document_blocking(&document)?;
                (
                    true,
                    false,
                    conflicts,
                    conflict_details,
                    1,
                    remote_id,
                    document,
                    applied,
                )
            }
            SyncMode::PushOnly => {
                let envelope =
                    encrypt_sync_document(&local, &target.passphrase).map_err(|error| {
                        RuntimeError::InvalidArgument(format!("无法加密同步数据: {error}"))
                    })?;
                let bytes = serde_json::to_vec(&envelope).map_err(|error| {
                    RuntimeError::InvalidArgument(format!("无法编码同步数据: {error}"))
                })?;
                let pushed = provider
                    .push(&bytes, PushCondition::Any)
                    .await
                    .map_err(map_remote_sync_error)?;
                (
                    false,
                    true,
                    Vec::new(),
                    Vec::new(),
                    1,
                    pushed.remote_id,
                    local,
                    SyncApplyReport::default(),
                )
            }
        };
        let (pulled, pushed, conflicts, conflict_details, attempts, remote_id, _document, applied) =
            outcome;
        let completed_at_ms = now_ms();
        let result = SyncRunResult {
            target_id: target.id.clone(),
            mode: target.mode,
            pulled,
            pushed,
            conflicts: conflicts.clone(),
            attempts,
            remote_id,
            applied,
            completed_at_ms,
        };
        let mut updated_targets = targets;
        if let Some(saved) = updated_targets.iter_mut().find(|item| item.id == target.id) {
            saved.last_synced_at = Some(completed_at_ms);
            saved.last_conflicts = Some(u32::try_from(conflicts.len()).unwrap_or(u32::MAX));
            saved.last_conflict_details = conflict_details;
            saved.last_result = Some(format!(
                "{} · 冲突 {} · 尝试 {}",
                match target.mode {
                    SyncMode::Bidirectional => "双向完成",
                    SyncMode::PullOnly => "拉取完成",
                    SyncMode::PushOnly => "上传完成",
                },
                conflicts.len(),
                attempts
            ));
            self.store_sync_targets(&updated_targets)?;
        }
        Ok(result)
    }

    fn load_sync_targets(&self) -> Result<Vec<SyncTargetConfig>, RuntimeError> {
        let codec = self.ai_codec()?;
        let settings = self.settings_blocking()?;
        let Some(encoded) = settings.extra.get(SYNC_TARGETS_SETTING_KEY) else {
            return Ok(Vec::new());
        };
        let encoded = encoded
            .as_str()
            .ok_or_else(|| RuntimeError::InvalidArgument("同步配置必须是加密字符串".to_owned()))?;
        let json = codec.decrypt(encoded)?;
        let targets: Vec<SyncTargetConfig> = serde_json::from_str(&json)
            .map_err(|_| RuntimeError::InvalidArgument("同步配置无法解码".to_owned()))?;
        for target in &targets {
            target.validate()?;
        }
        Ok(targets)
    }

    fn store_sync_targets(&self, targets: &[SyncTargetConfig]) -> Result<(), RuntimeError> {
        let codec = self.ai_codec()?;
        let empty = targets.is_empty();
        let encoded = if empty {
            String::new()
        } else {
            let json = serde_json::to_string(targets)
                .map_err(|_| RuntimeError::InvalidArgument("无法编码同步配置".to_owned()))?;
            codec.encrypt(&json)?
        };
        self.update_settings_blocking(move |settings| {
            if empty {
                settings.extra.remove(SYNC_TARGETS_SETTING_KEY);
            } else {
                settings.extra.insert(
                    SYNC_TARGETS_SETTING_KEY.to_owned(),
                    Value::String(encoded.clone()),
                );
            }
        })?;
        Ok(())
    }

    fn sync_device_id(&self) -> Result<String, RuntimeError> {
        let settings = self.settings_blocking()?;
        if let Some(device_id) = settings
            .extra
            .get(SYNC_DEVICE_SETTING_KEY)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty() && value.len() <= 128)
            .map(ToOwned::to_owned)
        {
            return Ok(device_id);
        }
        let device_id = format!("device-{}-{}", now_ms(), std::process::id());
        let stored = device_id.clone();
        self.update_settings_blocking(move |settings| {
            settings
                .extra
                .insert(SYNC_DEVICE_SETTING_KEY.to_owned(), Value::String(stored));
        })?;
        Ok(device_id)
    }

    pub fn build_sync_document_blocking(
        &self,
        scopes: &SyncScopes,
    ) -> Result<SyncDocument, RuntimeError> {
        let repository = self.repository()?;
        let device_id = self.sync_device_id()?;
        let now = now_ms();
        let mut document = SyncDocument::new(device_id.clone(), now, scopes.clone());
        if scopes.machines {
            let machines = block_on(repository.list())?;
            for machine in machines {
                let public = machine.public_view();
                let mut data = Map::new();
                data.insert("id".to_owned(), Value::String(machine.id.to_string()));
                data.insert("name".to_owned(), Value::String(machine.name.clone()));
                data.insert("host".to_owned(), Value::String(machine.host.clone()));
                data.insert("port".to_owned(), Value::from(machine.port));
                data.insert("user".to_owned(), Value::String(machine.user.clone()));
                data.insert(
                    "protocol".to_owned(),
                    Value::String(machine.protocol.as_str().to_owned()),
                );
                data.insert(
                    "authMethod".to_owned(),
                    Value::String(machine.auth_method.as_str().to_owned()),
                );
                data.insert(
                    "keyPath".to_owned(),
                    Value::String(machine.credentials.key_path.clone()),
                );
                data.insert(
                    "outboundProxyMode".to_owned(),
                    Value::String(machine.outbound_proxy_mode.as_str().to_owned()),
                );
                data.insert(
                    "outboundProxyHost".to_owned(),
                    Value::String(machine.outbound_proxy_host.clone()),
                );
                data.insert(
                    "outboundProxyPort".to_owned(),
                    Value::from(machine.outbound_proxy_port),
                );
                data.insert(
                    "outboundProxyUsername".to_owned(),
                    Value::String(machine.outbound_proxy_username.clone()),
                );
                data.insert(
                    "outboundProxyCommand".to_owned(),
                    Value::String(machine.outbound_proxy_command.clone()),
                );
                data.insert(
                    "identityAgent".to_owned(),
                    Value::String(machine.identity_agent.clone()),
                );
                data.insert(
                    "forwardAgent".to_owned(),
                    Value::Bool(machine.forward_agent),
                );
                if scopes.credentials {
                    if !machine.credentials.auth_value.is_empty() {
                        data.insert(
                            "authValue".to_owned(),
                            Value::String(machine.credentials.auth_value.expose().to_owned()),
                        );
                    }
                    if !machine.credentials.key_pass.is_empty() {
                        data.insert(
                            "keyPass".to_owned(),
                            Value::String(machine.credentials.key_pass.expose().to_owned()),
                        );
                    }
                    if !machine.credentials.sudo_password.is_empty() {
                        data.insert(
                            "sudoPassword".to_owned(),
                            Value::String(machine.credentials.sudo_password.expose().to_owned()),
                        );
                    }
                    if !machine.credentials.proxy_password.is_empty() {
                        data.insert(
                            "outboundProxyPassword".to_owned(),
                            Value::String(machine.credentials.proxy_password.expose().to_owned()),
                        );
                    }
                    if !machine.credentials.key_certificate.is_empty() {
                        data.insert(
                            "keyCertificate".to_owned(),
                            Value::String(machine.credentials.key_certificate.expose().to_owned()),
                        );
                    }
                    if !machine.credentials.totp_secret.is_empty() {
                        data.insert(
                            "totpSecret".to_owned(),
                            Value::String(machine.credentials.totp_secret.expose().to_owned()),
                        );
                    }
                }
                data.insert(
                    "proxyJump".to_owned(),
                    Value::String(machine.proxy_jump.to_string()),
                );
                data.insert(
                    "groupId".to_owned(),
                    Value::String(machine.group_id.clone()),
                );
                data.insert("remark".to_owned(), Value::String(machine.remark.clone()));
                data.insert(
                    "tags".to_owned(),
                    Value::Array(machine.tags.iter().cloned().map(Value::String).collect()),
                );
                data.insert("isTop".to_owned(), Value::Bool(machine.is_top));
                data.insert("position".to_owned(), Value::from(machine.position));
                data.insert(
                    "loginShell".to_owned(),
                    Value::String(machine.login_shell.clone()),
                );
                data.insert(
                    "serverAliveInterval".to_owned(),
                    Value::from(machine.server_alive_interval),
                );
                data.insert(
                    "serverAliveCountMax".to_owned(),
                    Value::from(machine.server_alive_count_max),
                );
                data.insert(
                    "identitiesOnly".to_owned(),
                    Value::Bool(machine.identities_only),
                );
                data.insert(
                    "statusState".to_owned(),
                    Value::String(format!("{:?}", public.status).to_lowercase()),
                );
                data.insert(
                    "lastCheckedAt".to_owned(),
                    public
                        .last_checked_at
                        .map(Value::from)
                        .unwrap_or(Value::Null),
                );
                data.insert(
                    "latencyMs".to_owned(),
                    public.latency_ms.map(Value::from).unwrap_or(Value::Null),
                );
                data.insert(
                    "refreshError".to_owned(),
                    Value::String(public.refresh_error.clone()),
                );
                let record = SyncRecord::new(
                    "machines",
                    public.id.as_str(),
                    machine.updated_at.max(now),
                    device_id.clone(),
                    data,
                )
                .with_local_only_fields([
                    "keyPath",
                    "position",
                    "statusState",
                    "lastCheckedAt",
                    "latencyMs",
                    "refreshError",
                ]);
                document.records.push(record);
            }
        }

        let settings = self.settings_blocking()?;
        if scopes.settings {
            let mut data = Map::new();
            data.insert("autoRefresh".to_owned(), Value::Bool(settings.auto_refresh));
            data.insert(
                "autoRefreshConfigured".to_owned(),
                Value::Bool(settings.auto_refresh_configured),
            );
            for (key, target) in [
                ("ui.terminalFontSize", "terminalFontSize"),
                ("ui.hostView", "hostView"),
            ] {
                if let Some(value) = settings.extra.get(key) {
                    data.insert(target.to_owned(), value.clone());
                }
            }
            document.records.push(SyncRecord::new(
                "settings",
                "workspace",
                now,
                device_id.clone(),
                data,
            ));
        }
        if scopes.snippets {
            let snippets = settings
                .extra
                .get("ui.snippets")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new()));
            let mut data = Map::new();
            data.insert("snippets".to_owned(), snippets);
            document.records.push(SyncRecord::new(
                "snippets",
                "workspace",
                now,
                device_id.clone(),
                data,
            ));
        }
        if scopes.notes {
            let folders = repository.list_note_folders()?;
            for folder in folders {
                let mut data = Map::new();
                data.insert("entity".to_owned(), Value::String("folder".to_owned()));
                data.insert("name".to_owned(), Value::String(folder.name.clone()));
                data.insert(
                    "parentId".to_owned(),
                    folder
                        .parent_id
                        .as_ref()
                        .map(|id| Value::String(id.as_str().to_owned()))
                        .unwrap_or(Value::Null),
                );
                data.insert("position".to_owned(), Value::from(folder.position));
                data.insert("createdAt".to_owned(), Value::from(folder.created_at));
                data.insert("updatedAt".to_owned(), Value::from(folder.updated_at));
                document.records.push(
                    SyncRecord::new(
                        "notes",
                        format!("folder:{}", folder.id.as_str()),
                        folder.updated_at.max(now),
                        device_id.clone(),
                        data,
                    )
                    .with_local_only_fields(["position"]),
                );
            }
            for note in self.list_notes_blocking(&NoteQuery::default())? {
                let mut data = Map::new();
                data.insert("entity".to_owned(), Value::String("note".to_owned()));
                data.insert("title".to_owned(), Value::String(note.title.clone()));
                data.insert(
                    "body".to_owned(),
                    Value::String(note.body.expose().to_owned()),
                );
                data.insert("summary".to_owned(), Value::String(note.summary.clone()));
                data.insert(
                    "folderId".to_owned(),
                    note.folder_id
                        .as_ref()
                        .map(|id| Value::String(id.as_str().to_owned()))
                        .unwrap_or(Value::Null),
                );
                data.insert("hostId".to_owned(), Value::String(note.host_id.clone()));
                data.insert(
                    "localPath".to_owned(),
                    Value::String(note.local_path.clone()),
                );
                data.insert(
                    "tags".to_owned(),
                    Value::Array(note.tags.iter().cloned().map(Value::String).collect()),
                );
                data.insert("isPinned".to_owned(), Value::Bool(note.is_pinned));
                data.insert("isFavorite".to_owned(), Value::Bool(note.is_favorite));
                data.insert("position".to_owned(), Value::from(note.position));
                data.insert("createdAt".to_owned(), Value::from(note.created_at));
                data.insert("updatedAt".to_owned(), Value::from(note.updated_at));
                data.insert(
                    "lastViewedAt".to_owned(),
                    note.last_viewed_at.map(Value::from).unwrap_or(Value::Null),
                );
                document.records.push(
                    SyncRecord::new(
                        "notes",
                        format!("note:{}", note.id.as_str()),
                        note.updated_at.max(now),
                        device_id.clone(),
                        data,
                    )
                    .with_local_only_fields([
                        "localPath",
                        "position",
                        "lastViewedAt",
                    ]),
                );
            }
        }
        document.validate().map_err(map_merge_error)?;
        Ok(document)
    }

    pub fn apply_sync_document_blocking(
        &self,
        document: &SyncDocument,
    ) -> Result<SyncApplyReport, RuntimeError> {
        document.validate().map_err(map_merge_error)?;
        let repository = self.repository()?;
        let now = now_ms();
        let scopes = document.scopes.clone();
        let mut report = SyncApplyReport::default();

        if scopes.machines {
            for record in &document.records {
                if record.collection != "machines" {
                    continue;
                }
                let id = MachineId::parse(record.id.clone())?;
                if record.deleted_at_ms.is_some() {
                    if block_on(repository.delete(&id))? {
                        report.machines += 1;
                    }
                    continue;
                }
                let input = machine_input_from_record(&record.data, scopes.credentials);
                let existing = block_on(repository.get(&id))?;
                if let Some(mut machine) = existing {
                    machine.apply_input(input, record.updated_at_ms.max(now))?;
                    if block_on(repository.update(machine))? {
                        report.machines += 1;
                    }
                } else {
                    let machine = Machine::create(id, input, record.updated_at_ms.max(now))?;
                    block_on(repository.insert(machine))?;
                    report.machines += 1;
                }
            }
        }

        for record in &document.records {
            if record.collection == "settings" && scopes.allows("settings") {
                let deleted = record.deleted_at_ms.is_some();
                let data = record.data.clone();
                self.update_settings_blocking(move |settings| {
                    if deleted {
                        settings.extra.remove("ui.terminalFontSize");
                        settings.extra.remove("ui.hostView");
                    } else {
                        if let Some(value) = data.get("autoRefresh").and_then(Value::as_bool) {
                            settings.auto_refresh = value;
                        }
                        if let Some(value) =
                            data.get("autoRefreshConfigured").and_then(Value::as_bool)
                        {
                            settings.auto_refresh_configured = value;
                        }
                        if let Some(value) = data.get("terminalFontSize") {
                            settings
                                .extra
                                .insert("ui.terminalFontSize".to_owned(), value.clone());
                        }
                        if let Some(value) = data.get("hostView") {
                            settings
                                .extra
                                .insert("ui.hostView".to_owned(), value.clone());
                        }
                    }
                })?;
                report.settings_applied = true;
            } else if record.collection == "snippets" && scopes.allows("snippets") {
                let deleted = record.deleted_at_ms.is_some();
                let snippets = record.data.get("snippets").cloned();
                self.update_settings_blocking(move |settings| {
                    if deleted {
                        settings.extra.remove("ui.snippets");
                    } else if let Some(value) = snippets {
                        settings.extra.insert("ui.snippets".to_owned(), value);
                    }
                })?;
                report.snippets_applied = true;
            }
        }

        if scopes.notes {
            self.apply_notes_records(document, &mut report, now)?;
        }
        Ok(report)
    }

    fn apply_notes_records(
        &self,
        document: &SyncDocument,
        report: &mut SyncApplyReport,
        now: i64,
    ) -> Result<(), RuntimeError> {
        let repository = self.repository()?;
        let note_records = document
            .records
            .iter()
            .filter(|record| record.collection == "notes")
            .collect::<Vec<_>>();
        let folder_updates = note_records
            .iter()
            .filter(|record| {
                record.deleted_at_ms.is_none()
                    && record.data.get("entity").and_then(Value::as_str) == Some("folder")
            })
            .copied()
            .collect::<Vec<_>>();
        let mut pending = folder_updates;
        for _ in 0..=pending.len() {
            if pending.is_empty() {
                break;
            }
            let pending_count = pending.len();
            let mut deferred = Vec::new();
            for record in pending {
                let Some(raw_id) = record.id.strip_prefix("folder:") else {
                    continue;
                };
                let id = NoteFolderId::parse(raw_id)?;
                let parent_id = record
                    .data
                    .get("parentId")
                    .and_then(Value::as_str)
                    .map(NoteFolderId::parse)
                    .transpose()?;
                if let Some(parent) = parent_id.as_ref()
                    && repository.get_note_folder(parent)?.is_none()
                {
                    deferred.push(record);
                    continue;
                }
                let name = record
                    .data
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let existing = repository.get_note_folder(&id)?;
                if existing.is_some() {
                    repository.update_note_folder(
                        &id,
                        Some(name),
                        Some(parent_id),
                        record.data.get("position").and_then(Value::as_i64),
                        record.updated_at_ms.max(now),
                    )?;
                } else {
                    let mut folder = orbit_domain::NoteFolder::create(
                        id.clone(),
                        name,
                        parent_id,
                        record
                            .data
                            .get("position")
                            .and_then(Value::as_i64)
                            .unwrap_or(0),
                        record.updated_at_ms.max(now),
                    )?;
                    if let Some(position) = record.data.get("position").and_then(Value::as_i64) {
                        folder.position = position;
                    }
                    repository.create_note_folder_with_id(
                        id,
                        &folder.name,
                        folder.parent_id,
                        folder.position,
                        folder.created_at,
                    )?;
                }
                report.note_folders += 1;
            }
            if deferred.len() == pending_count {
                return Err(RuntimeError::InvalidArgument(
                    "同步笔记文件夹的父级关系无法解析".to_owned(),
                ));
            }
            pending = deferred;
        }

        for record in &note_records {
            if record.data.get("entity").and_then(Value::as_str) != Some("note") {
                continue;
            }
            let Some(raw_id) = record.id.strip_prefix("note:") else {
                continue;
            };
            let id = NoteId::parse(raw_id)?;
            if record.deleted_at_ms.is_some() {
                if repository.delete_note(&id)? {
                    report.notes += 1;
                }
                continue;
            }
            let data = &record.data;
            let title = data
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let body = data.get("body").and_then(Value::as_str).unwrap_or_default();
            let folder_id = data
                .get("folderId")
                .and_then(Value::as_str)
                .map(NoteFolderId::parse)
                .transpose()?;
            let host_id = data
                .get("hostId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let tags = data
                .get("tags")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let is_pinned = data
                .get("isPinned")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let is_favorite = data
                .get("isFavorite")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if repository.get_note(&id)?.is_some() {
                repository.update_note(
                    &id,
                    NoteUpdate {
                        title: Some(title.to_owned()),
                        body: Some(SecretString::from(body.to_owned())),
                        folder_id: Some(folder_id),
                        host_id: Some(host_id.to_owned()),
                        tags: Some(tags),
                        is_pinned: Some(is_pinned),
                        is_favorite: Some(is_favorite),
                        ..NoteUpdate::default()
                    },
                    record.updated_at_ms.max(now),
                )?;
            } else {
                repository.create_note_with_id(
                    id,
                    NoteInput {
                        title: title.to_owned(),
                        body: SecretString::from(body.to_owned()),
                        folder_id,
                        host_id: host_id.to_owned(),
                        tags,
                        is_pinned,
                        is_favorite,
                        position: 0,
                        ..NoteInput::default()
                    },
                    record.updated_at_ms.max(now),
                )?;
            }
            report.notes += 1;
        }

        for record in &note_records {
            if record.deleted_at_ms.is_none()
                || record.data.get("entity").and_then(Value::as_str) != Some("folder")
            {
                continue;
            }
            let Some(raw_id) = record.id.strip_prefix("folder:") else {
                continue;
            };
            let id = NoteFolderId::parse(raw_id)?;
            if repository.delete_note_folder(&id, now)? {
                report.note_folders += 1;
            }
        }
        Ok(())
    }

    pub fn managed_backup_directory_blocking(&self) -> PathBuf {
        self.paths().data_dir.join("backups")
    }

    pub fn managed_backup_policy_blocking(&self) -> Result<BackupRetentionPolicy, RuntimeError> {
        let settings = self.settings_blocking()?;
        let Some(value) = settings.extra.get(MANAGED_BACKUP_POLICY_SETTING_KEY) else {
            return Ok(BackupRetentionPolicy::default());
        };
        let object = value
            .as_object()
            .ok_or_else(|| RuntimeError::InvalidArgument("托管备份保留策略格式无效".to_owned()))?;
        let policy = BackupRetentionPolicy {
            max_count: policy_u64(
                object,
                "max_count",
                BackupRetentionPolicy::default().max_count as u64,
            )?
            .try_into()
            .map_err(|_| RuntimeError::InvalidArgument("托管备份保留数量无效".to_owned()))?,
            max_total_bytes: policy_u64(
                object,
                "max_total_bytes",
                BackupRetentionPolicy::default().max_total_bytes,
            )?,
            max_age_days: policy_u64(
                object,
                "max_age_days",
                u64::from(BackupRetentionPolicy::default().max_age_days),
            )?
            .try_into()
            .map_err(|_| RuntimeError::InvalidArgument("托管备份保留天数无效".to_owned()))?,
        };
        policy
            .validate()
            .map_err(|error| RuntimeError::InvalidArgument(error.to_string()))?;
        Ok(policy)
    }

    pub fn save_managed_backup_policy_blocking(
        &self,
        policy: BackupRetentionPolicy,
    ) -> Result<BackupRetentionPolicy, RuntimeError> {
        policy
            .validate()
            .map_err(|error| RuntimeError::InvalidArgument(error.to_string()))?;
        let value = json!({
            "max_count": policy.max_count,
            "max_total_bytes": policy.max_total_bytes,
            "max_age_days": policy.max_age_days,
        });
        self.update_settings_blocking(move |settings| {
            settings
                .extra
                .insert(MANAGED_BACKUP_POLICY_SETTING_KEY.to_owned(), value.clone());
        })?;
        Ok(policy)
    }

    pub fn list_managed_backups_blocking(&self) -> Result<Vec<ManagedBackupFile>, RuntimeError> {
        let directory = self.managed_backup_directory_blocking();
        list_managed_backups(&directory)
            .map_err(|error| RuntimeError::InvalidArgument(error.to_string()))
    }

    pub fn validate_managed_backups_blocking(
        &self,
    ) -> Result<Vec<ManagedBackupFile>, RuntimeError> {
        self.list_managed_backups_blocking()
    }

    pub fn validate_managed_backup_blocking(
        &self,
        name: &str,
    ) -> Result<ManagedBackupFile, RuntimeError> {
        let path = managed_backup_path(&self.managed_backup_directory_blocking(), name)?;
        let normalized_name = name.trim().to_owned();
        let validation = validate_managed_backup_file(&path);
        let metadata = fs::symlink_metadata(&path).ok();
        let size_bytes = metadata
            .as_ref()
            .filter(|metadata| metadata.is_file())
            .map_or(0, fs::Metadata::len);
        let modified_ms = metadata
            .as_ref()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|duration| i64::try_from(duration.as_millis()).ok())
            .unwrap_or(0);
        Ok(ManagedBackupFile {
            name: normalized_name,
            size_bytes,
            modified_ms,
            validation,
        })
    }

    pub fn create_managed_backup_blocking(
        &self,
        password: &str,
    ) -> Result<ManagedBackupFile, RuntimeError> {
        let directory = self.managed_backup_directory_blocking();
        ensure_private_backup_directory(&directory)?;
        let now = now_ms();
        let path = unique_managed_backup_path(&directory, now)?;
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| RuntimeError::InvalidArgument("托管备份文件名无效".to_owned()))?
            .to_owned();
        self.export_native_backup_blocking(password, &path)?;
        let metadata =
            fs::metadata(&path).map_err(|error| RuntimeError::io("读取托管备份", &path, error))?;
        let validation = validate_managed_backup_file(&path);
        if !validation.is_valid() {
            return Err(RuntimeError::InvalidArgument(
                "新创建的托管备份完整性校验失败".to_owned(),
            ));
        }
        Ok(ManagedBackupFile {
            name,
            size_bytes: metadata.len(),
            modified_ms: metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .and_then(|duration| i64::try_from(duration.as_millis()).ok())
                .unwrap_or(now),
            validation,
        })
    }

    pub fn restore_managed_backup_blocking(
        &self,
        name: &str,
        password: &str,
    ) -> Result<NativeBackupRestore, RuntimeError> {
        let path = managed_backup_path(&self.managed_backup_directory_blocking(), name)?;
        self.restore_native_backup_blocking(password, &path)
    }

    pub fn delete_managed_backup_blocking(&self, name: &str) -> Result<bool, RuntimeError> {
        let path = managed_backup_path(&self.managed_backup_directory_blocking(), name)?;
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(RuntimeError::io("检查托管备份", &path, error)),
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(RuntimeError::invalid_path(&path, "托管备份不是普通文件"));
        }
        fs::remove_file(&path).map_err(|error| RuntimeError::io("删除托管备份", &path, error))?;
        Ok(true)
    }

    pub fn prune_managed_backups_blocking(
        &self,
        policy: BackupRetentionPolicy,
    ) -> Result<BackupPruneReport, RuntimeError> {
        let directory = self.managed_backup_directory_blocking();
        prune_managed_backups(&directory, policy, now_ms())
            .map_err(|error| RuntimeError::InvalidArgument(error.to_string()))
    }
}

fn build_sync_provider(config: &SyncProviderConfig) -> Result<Box<dyn SyncProvider>, RuntimeError> {
    match config {
        SyncProviderConfig::WebDav {
            endpoint,
            username,
            password,
            allow_insecure_http,
            timeout_secs,
        } => {
            let client = WebDavClient::new(WebDavConfig {
                endpoint: endpoint.clone(),
                username: username.clone(),
                password: password.clone(),
                allow_insecure_http: *allow_insecure_http,
                timeout_secs: *timeout_secs,
            })
            .map_err(map_remote_sync_error)?;
            Ok(Box::new(client))
        }
        SyncProviderConfig::GitHubGist {
            token,
            gist_id,
            filename,
            api_base,
            allow_insecure_http,
            timeout_secs,
        } => {
            let client = GitHubGistClient::new(GitHubGistConfig {
                token: token.clone(),
                gist_id: gist_id.clone(),
                filename: filename.clone(),
                api_base: api_base.clone(),
                allow_insecure_http: *allow_insecure_http,
                timeout_secs: *timeout_secs,
            })
            .map_err(map_remote_sync_error)?;
            Ok(Box::new(client))
        }
        SyncProviderConfig::Gitea {
            endpoint,
            token,
            owner,
            repo,
            file_path,
            branch,
            allow_insecure_http,
            timeout_secs,
        } => {
            let client = GiteaClient::new(GiteaConfig {
                endpoint: endpoint.clone(),
                token: token.clone(),
                owner: owner.clone(),
                repo: repo.clone(),
                file_path: file_path.clone(),
                branch: branch.clone(),
                allow_insecure_http: *allow_insecure_http,
                timeout_secs: *timeout_secs,
            })
            .map_err(map_remote_sync_error)?;
            Ok(Box::new(client))
        }
        SyncProviderConfig::GitLab {
            endpoint,
            token,
            project,
            file_path,
            branch,
            allow_insecure_http,
            timeout_secs,
        } => {
            let client = GitLabClient::new(GitLabConfig {
                endpoint: endpoint.clone(),
                token: token.clone(),
                project: project.clone(),
                file_path: file_path.clone(),
                branch: branch.clone(),
                allow_insecure_http: *allow_insecure_http,
                timeout_secs: *timeout_secs,
            })
            .map_err(map_remote_sync_error)?;
            Ok(Box::new(client))
        }
        SyncProviderConfig::Gitee {
            endpoint,
            token,
            owner,
            repo,
            file_path,
            branch,
            allow_insecure_http,
            timeout_secs,
        } => {
            let client = GiteeClient::new(GiteeConfig {
                endpoint: endpoint.clone(),
                token: token.clone(),
                owner: owner.clone(),
                repo: repo.clone(),
                file_path: file_path.clone(),
                branch: branch.clone(),
                allow_insecure_http: *allow_insecure_http,
                timeout_secs: *timeout_secs,
            })
            .map_err(map_remote_sync_error)?;
            Ok(Box::new(client))
        }
        SyncProviderConfig::Cnb {
            endpoint,
            token,
            project,
            file_path,
            branch,
            allow_insecure_http,
            timeout_secs,
        } => {
            let client = CnbClient::new(CnbConfig {
                endpoint: endpoint.clone(),
                token: token.clone(),
                project: project.clone(),
                file_path: file_path.clone(),
                branch: branch.clone(),
                allow_insecure_http: *allow_insecure_http,
                timeout_secs: *timeout_secs,
            })
            .map_err(map_remote_sync_error)?;
            Ok(Box::new(client))
        }
        SyncProviderConfig::S3 {
            endpoint,
            region,
            bucket,
            key,
            access_key,
            secret_key,
            path_style,
            allow_insecure_http,
            timeout_secs,
        } => {
            let client = S3Client::new(S3Config {
                endpoint: endpoint.clone(),
                region: region.clone(),
                bucket: bucket.clone(),
                key: key.clone(),
                access_key: access_key.clone(),
                secret_key: secret_key.clone(),
                path_style: *path_style,
                allow_insecure_http: *allow_insecure_http,
                timeout_secs: *timeout_secs,
            })
            .map_err(map_remote_sync_error)?;
            Ok(Box::new(client))
        }
    }
}

fn machine_input_from_record(data: &Map<String, Value>, include_credentials: bool) -> MachineInput {
    let string = |key: &str| data.get(key).and_then(Value::as_str).map(str::to_owned);
    let tags = data.get("tags").and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    });
    MachineInput {
        name: string("name"),
        host: string("host"),
        port: data
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok()),
        user: string("user"),
        protocol: string("protocol"),
        auth_method: string("authMethod"),
        auth_value: include_credentials
            .then(|| string("authValue"))
            .flatten()
            .map(SecretString::from),
        key_path: None,
        key_pass: include_credentials
            .then(|| string("keyPass"))
            .flatten()
            .map(SecretString::from),
        key_certificate: include_credentials
            .then(|| string("keyCertificate"))
            .flatten()
            .map(SecretString::from),
        totp_secret: include_credentials
            .then(|| string("totpSecret"))
            .flatten()
            .map(SecretString::from),
        proxy_jump: string("proxyJump"),
        group_id: string("groupId"),
        remark: string("remark"),
        is_top: data.get("isTop").and_then(Value::as_bool),
        position: data.get("position").and_then(Value::as_i64),
        sudo_password: include_credentials
            .then(|| string("sudoPassword"))
            .flatten()
            .map(SecretString::from),
        login_shell: string("loginShell"),
        tags,
        server_alive_interval: data
            .get("serverAliveInterval")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok()),
        server_alive_count_max: data
            .get("serverAliveCountMax")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok()),
        identities_only: data.get("identitiesOnly").and_then(Value::as_bool),
        outbound_proxy_mode: string("outboundProxyMode"),
        outbound_proxy_host: string("outboundProxyHost"),
        outbound_proxy_port: data
            .get("outboundProxyPort")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok()),
        outbound_proxy_username: string("outboundProxyUsername"),
        outbound_proxy_password: include_credentials
            .then(|| string("outboundProxyPassword"))
            .flatten()
            .map(SecretString::from),
        outbound_proxy_command: string("outboundProxyCommand"),
        identity_agent: string("identityAgent"),
        forward_agent: data.get("forwardAgent").and_then(Value::as_bool),
    }
}

fn map_remote_sync_error(error: RemoteSyncError) -> RuntimeError {
    RuntimeError::Internal(format!("云同步连接失败: {error}"))
}

fn map_sync_run_error(error: SyncRunError) -> RuntimeError {
    match error {
        SyncRunError::Remote(error) => map_remote_sync_error(error),
        SyncRunError::Merge(error) => {
            RuntimeError::InvalidArgument(format!("云同步数据无效: {error}"))
        }
        SyncRunError::Envelope(message) => {
            RuntimeError::InvalidArgument(format!("云同步信封无效: {message}"))
        }
    }
}

fn map_merge_error(error: MergeError) -> RuntimeError {
    RuntimeError::InvalidArgument(format!("云同步数据无效: {error}"))
}

fn summarize_sync_conflicts(
    conflicts: &[SyncConflict],
    local: &SyncDocument,
    resolved_at_ms: i64,
) -> Vec<SyncConflictSummary> {
    let local_clocks = local
        .records
        .iter()
        .map(|record| {
            (
                (
                    record.collection.as_str().to_owned(),
                    record.id.as_str().to_owned(),
                ),
                &record.clock,
            )
        })
        .collect::<HashMap<_, _>>();
    conflicts
        .iter()
        .map(|conflict| {
            let winner = if local_clocks
                .get(&(conflict.collection.clone(), conflict.id.clone()))
                .is_some_and(|clock| *clock == &conflict.kept_clock)
            {
                SyncConflictWinner::Local
            } else {
                SyncConflictWinner::Remote
            };
            SyncConflictSummary {
                collection: sanitize_conflict_label(&conflict.collection),
                id: sanitize_conflict_label(&conflict.id),
                winner,
                resolved_at_ms,
                kept_at_ms: conflict.kept_clock.wall_ms,
                rejected_at_ms: conflict.rejected_clock.wall_ms,
            }
        })
        .collect()
}

fn sanitize_conflict_label(value: &str) -> String {
    let sanitized = value
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_CONFLICT_SUMMARY_TEXT_CHARS)
        .collect::<String>();
    if sanitized.is_empty() {
        "（空标识）".to_owned()
    } else {
        sanitized
    }
}

fn policy_u64(object: &Map<String, Value>, key: &str, default: u64) -> Result<u64, RuntimeError> {
    match object.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_u64()
            .ok_or_else(|| RuntimeError::InvalidArgument("托管备份保留策略格式无效".to_owned())),
    }
}

fn ensure_private_backup_directory(path: &Path) -> Result<(), RuntimeError> {
    fs::create_dir_all(path).map_err(|error| RuntimeError::io("创建托管备份目录", path, error))?;
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| RuntimeError::io("检查托管备份目录", path, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(RuntimeError::invalid_path(path, "托管备份目录不是普通目录"));
    }
    orbit_storage::restrict_private_path(path, true)
        .map_err(|error| RuntimeError::io("限制托管备份目录权限", path, error))
}

fn managed_backup_path(directory: &Path, name: &str) -> Result<PathBuf, RuntimeError> {
    let name = name.trim();
    if name.is_empty()
        || name.len() > 255
        || name.contains(['/', '\\', '\0'])
        || name == "."
        || name == ".."
        || !name.ends_with(".orbitbackup")
        || Path::new(name).file_name().and_then(|value| value.to_str()) != Some(name)
    {
        return Err(RuntimeError::InvalidArgument(
            "托管备份文件名无效".to_owned(),
        ));
    }
    Ok(directory.join(name))
}

fn unique_managed_backup_path(directory: &Path, now_ms: i64) -> Result<PathBuf, RuntimeError> {
    let base = suggested_backup_name(now_ms);
    let stem = base.trim_end_matches(".orbitbackup");
    for index in 0..10_000_u32 {
        let name = if index == 0 {
            base.clone()
        } else {
            format!("{stem}-{index}.orbitbackup")
        };
        let path = directory.join(name);
        if fs::symlink_metadata(&path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(path);
        }
    }
    Err(RuntimeError::InvalidArgument(
        "无法生成唯一的托管备份文件名".to_owned(),
    ))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread::JoinHandle;
    use std::time::Duration;

    use super::*;
    use crate::RuntimePaths;
    use orbit_sync::HybridLogicalClock;

    fn machine(name: &str, host: &str) -> MachineInput {
        MachineInput {
            name: Some(name.to_owned()),
            host: Some(host.to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("node-secret-password")),
            ..MachineInput::default()
        }
    }

    fn machine_scopes() -> SyncScopes {
        SyncScopes {
            machines: true,
            settings: false,
            snippets: false,
            notes: false,
            proxies: false,
            forwards: false,
            known_hosts: false,
            ai: false,
            workspace: false,
            credentials: false,
        }
    }

    fn sample_target(id: &str, interval_minutes: Option<u32>) -> SyncTargetConfig {
        SyncTargetConfig {
            id: id.to_owned(),
            name: format!("Target {id}"),
            provider: SyncProviderConfig::WebDav {
                endpoint: "https://dav.example.com/sync.json".to_owned(),
                username: None,
                password: None,
                allow_insecure_http: false,
                timeout_secs: 15,
            },
            passphrase: "scheduler-secret-passphrase".to_owned(),
            mode: SyncMode::Bidirectional,
            scopes: machine_scopes(),
            enabled: true,
            interval_minutes,
            last_synced_at: None,
            last_result: None,
            last_conflicts: None,
            last_conflict_details: Vec::new(),
        }
    }

    fn dummy_run(target_id: &str, completed_at_ms: i64) -> SyncRunResult {
        SyncRunResult {
            target_id: target_id.to_owned(),
            mode: SyncMode::Bidirectional,
            pulled: true,
            pushed: false,
            conflicts: Vec::new(),
            attempts: 1,
            remote_id: None,
            applied: SyncApplyReport::default(),
            completed_at_ms,
        }
    }

    #[test]
    fn sync_targets_are_encrypted_validated_and_crud_roundtrips() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let mut target = SyncTargetConfig {
            id: String::new(),
            name: "Encrypted Gist".to_owned(),
            provider: SyncProviderConfig::GitHubGist {
                token: "github-top-secret-token".to_owned(),
                gist_id: None,
                filename: "orbitdesk-sync.json".to_owned(),
                api_base: "https://api.github.com".to_owned(),
                allow_insecure_http: false,
                timeout_secs: 30,
            },
            passphrase: "sync-super-secret-passphrase".to_owned(),
            mode: SyncMode::Bidirectional,
            scopes: SyncScopes::safe_default(),
            enabled: true,
            interval_minutes: Some(30),
            last_synced_at: None,
            last_result: None,
            last_conflicts: None,
            last_conflict_details: Vec::new(),
        };
        let saved = runtime
            .save_sync_target_blocking(target.clone())
            .expect("save target");
        assert_eq!(saved.len(), 1);
        let first = saved[0].clone();
        assert!(first.id.starts_with("sync-"));
        assert!(!first.scopes.credentials);

        let settings = runtime.settings_blocking().expect("settings");
        let encoded = settings
            .extra
            .get(SYNC_TARGETS_SETTING_KEY)
            .and_then(Value::as_str)
            .expect("encrypted targets setting");
        assert!(encoded.len() > 100);
        assert!(!encoded.contains("github-top-secret-token"));
        assert!(!encoded.contains("sync-super-secret-passphrase"));
        assert!(!encoded.contains("Encrypted Gist"));
        assert!(!encoded.contains("GitHubGist"));

        let loaded = runtime.list_sync_targets_blocking().expect("load targets");
        assert_eq!(loaded, vec![first.clone()]);
        let debug = format!("{:?}", loaded[0]);
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("github-top-secret-token"));
        assert!(!debug.contains("sync-super-secret-passphrase"));

        target.id.clear();
        target.name = "Second target".to_owned();
        target.provider = SyncProviderConfig::WebDav {
            endpoint: "https://dav.example.com/state.json".to_owned(),
            username: Some("ops".to_owned()),
            password: Some("webdav-secret".to_owned()),
            allow_insecure_http: false,
            timeout_secs: 15,
        };
        let two = runtime
            .save_sync_target_blocking(target)
            .expect("save second target");
        assert_eq!(two.len(), 2);
        assert_ne!(two[0].id, two[1].id);

        let mut edited = first;
        edited.name = "Edited encrypted target".to_owned();
        edited.last_synced_at = Some(1_700_000_000_000);
        edited.last_result = Some("双向完成 · 冲突 0 · 尝试 1".to_owned());
        edited.last_conflicts = Some(0);
        let updated = runtime
            .save_sync_target_blocking(edited.clone())
            .expect("edit target");
        assert_eq!(updated.len(), 2);
        assert_eq!(
            updated
                .iter()
                .find(|target| target.id == edited.id)
                .expect("edited"),
            &edited
        );

        let mut invalid = edited.clone();
        invalid.name = "Invalid".to_owned();
        invalid.passphrase = "short".to_owned();
        let error = runtime
            .save_sync_target_blocking(invalid)
            .expect_err("invalid passphrase");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        assert_eq!(runtime.list_sync_targets_blocking().unwrap().len(), 2);

        let after_delete = runtime
            .delete_sync_target_blocking(&edited.id)
            .expect("delete target");
        assert_eq!(after_delete.len(), 1);
        assert_eq!(
            runtime
                .delete_sync_target_blocking(&edited.id)
                .expect_err("missing target")
                .code(),
            "INVALID_ARGUMENT"
        );
    }

    #[test]
    fn legacy_encrypted_sync_config_decodes_new_fields_with_defaults() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let target = sample_target("legacy-target", None);
        let mut legacy = serde_json::to_value(&target).expect("legacy target json");
        let object = legacy.as_object_mut().expect("target object");
        object.remove("interval_minutes");
        object.remove("last_conflict_details");
        object.remove("last_conflicts");
        let legacy_json = serde_json::to_string(&vec![legacy]).expect("legacy json");
        let encrypted = runtime
            .ai_codec()
            .expect("codec")
            .encrypt(&legacy_json)
            .expect("encrypt legacy");
        runtime
            .update_settings_blocking(move |settings| {
                settings.extra.insert(
                    SYNC_TARGETS_SETTING_KEY.to_owned(),
                    Value::String(encrypted),
                );
            })
            .expect("store legacy config");

        let loaded = runtime
            .list_sync_targets_blocking()
            .expect("decode legacy config");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "legacy-target");
        assert_eq!(loaded[0].interval_minutes, None);
        assert!(loaded[0].last_conflict_details.is_empty());
        assert_eq!(loaded[0].last_conflicts, None);
    }

    #[test]
    fn sync_interval_is_validated_and_encrypted_across_roundtrips() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        for invalid in [0, 4, 10_081, u32::MAX] {
            let error = runtime
                .save_sync_target_blocking(sample_target("invalid-interval", Some(invalid)))
                .expect_err("invalid interval");
            assert_eq!(error.code(), "INVALID_ARGUMENT");
            assert!(error.to_string().contains("5-10080"));
        }
        assert!(runtime.list_sync_targets_blocking().unwrap().is_empty());

        let mut target = sample_target("interval-target", Some(5));
        let saved = runtime
            .save_sync_target_blocking(target.clone())
            .expect("save periodic target");
        assert_eq!(saved[0].interval_minutes, Some(5));
        let encoded = runtime
            .settings_blocking()
            .expect("settings")
            .extra
            .get(SYNC_TARGETS_SETTING_KEY)
            .and_then(Value::as_str)
            .expect("encrypted setting")
            .to_owned();
        assert!(!encoded.contains("scheduler-secret-passphrase"));
        assert!(!encoded.contains("Target interval-target"));

        target.interval_minutes = None;
        let manual = runtime
            .save_sync_target_blocking(target.clone())
            .expect("switch to manual");
        assert_eq!(manual[0].interval_minutes, None);

        target.interval_minutes = Some(10_080);
        let weekly = runtime
            .save_sync_target_blocking(target.clone())
            .expect("save maximum interval");
        assert_eq!(weekly[0].interval_minutes, Some(10_080));
        assert_eq!(runtime.list_sync_targets_blocking().unwrap(), vec![target]);
    }

    #[test]
    fn conflict_summaries_are_sanitized_and_survive_editing() {
        let mut local = SyncDocument::new("local-device", 1_000, machine_scopes());
        local.records.push(SyncRecord::new(
            "machines",
            "machine-1",
            100,
            "local-device",
            Map::from_iter([(
                "password".to_owned(),
                Value::String("do-not-expose-this-payload".to_owned()),
            )]),
        ));
        let local_clock = local.records[0].clock.clone();
        let remote_clock = HybridLogicalClock::new(100, 1, "remote-device");
        let conflicts = vec![
            SyncConflict {
                collection: "machines".to_owned(),
                id: "machine-1".to_owned(),
                kept_clock: local_clock.clone(),
                rejected_clock: remote_clock.clone(),
            },
            SyncConflict {
                collection: "machines".to_owned(),
                id: "machine-1".to_owned(),
                kept_clock: remote_clock.clone(),
                rejected_clock: local_clock.clone(),
            },
            SyncConflict {
                collection: "notes\u{0000}\n".to_owned(),
                id: "x".repeat(200),
                kept_clock: remote_clock,
                rejected_clock: local_clock,
            },
        ];
        let summaries = summarize_sync_conflicts(&conflicts, &local, 9_000);
        assert_eq!(summaries.len(), 3);
        assert_eq!(summaries[0].winner, SyncConflictWinner::Local);
        assert_eq!(summaries[1].winner, SyncConflictWinner::Remote);
        assert_eq!(summaries[0].kept_at_ms, 100);
        assert_eq!(summaries[0].rejected_at_ms, 100);
        assert_eq!(summaries[0].resolved_at_ms, 9_000);
        assert_eq!(summaries[2].collection, "notes");
        assert_eq!(
            summaries[2].id.chars().count(),
            MAX_CONFLICT_SUMMARY_TEXT_CHARS
        );
        let serialized = serde_json::to_string(&summaries).expect("summary json");
        assert!(!serialized.contains("do-not-expose-this-payload"));
        assert!(!serialized.contains("password"));
        assert!(summaries[0].winner_label().contains("本地"));

        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let mut target = sample_target("conflict-target", Some(15));
        target.last_conflicts = Some(3);
        target.last_conflict_details = summaries.clone();
        runtime
            .save_sync_target_blocking(target.clone())
            .expect("save target with conflicts");
        let mut edited = target;
        edited.name = "Edited target".to_owned();
        edited.last_conflict_details.clear();
        let saved = runtime
            .save_sync_target_blocking(edited)
            .expect("edit target");
        assert_eq!(saved[0].last_conflict_details, summaries);
    }

    #[test]
    fn scheduler_computes_next_run_for_periodic_manual_and_disabled_targets() {
        let clock = Arc::new(AtomicI64::new(200_000));
        let clock_for_scheduler = Arc::clone(&clock);
        let scheduler = SyncScheduler::with_clock(
            SyncSchedulerOptions {
                max_attempts: 3,
                base_backoff_ms: 1_000,
                max_backoff_ms: 8_000,
            },
            move || clock_for_scheduler.load(Ordering::SeqCst),
        )
        .expect("scheduler");
        let mut periodic = sample_target("periodic", Some(10));
        periodic.last_synced_at = Some(100_000);
        let manual = sample_target("manual", None);
        let mut paused = sample_target("paused", Some(5));
        paused.enabled = false;
        scheduler.replace_targets(&[periodic.clone(), manual, paused]);

        assert_eq!(
            scheduler
                .target_status("periodic")
                .and_then(|status| status.next_run_at_ms),
            Some(700_000)
        );
        assert_eq!(
            scheduler
                .target_status("manual")
                .and_then(|status| status.next_run_at_ms),
            None
        );
        assert_eq!(
            scheduler
                .target_status("paused")
                .and_then(|status| status.next_run_at_ms),
            None
        );
        assert_eq!(scheduler.next_wake_delay_ms(), Some(500_000));
        assert!(scheduler.due_target_ids().is_empty());

        clock.store(699_999, Ordering::SeqCst);
        assert!(scheduler.due_target_ids().is_empty());
        clock.store(700_000, Ordering::SeqCst);
        assert_eq!(scheduler.due_target_ids(), vec!["periodic".to_owned()]);

        periodic.name = "Renamed periodic".to_owned();
        scheduler.replace_targets(&[periodic.clone()]);
        assert_eq!(
            scheduler
                .target_status("periodic")
                .and_then(|status| status.next_run_at_ms),
            Some(700_000)
        );
        periodic.interval_minutes = Some(20);
        scheduler.upsert_target(&periodic);
        assert_eq!(
            scheduler
                .target_status("periodic")
                .and_then(|status| status.next_run_at_ms),
            Some(1_300_000)
        );
    }

    #[test]
    fn scheduler_backoff_retries_are_bounded_and_success_resets_failures() {
        let now = 1_000_000;
        let clock = Arc::new(AtomicI64::new(now));
        let clock_for_scheduler = Arc::clone(&clock);
        let scheduler = SyncScheduler::with_clock(
            SyncSchedulerOptions {
                max_attempts: 3,
                base_backoff_ms: 1_000,
                max_backoff_ms: 8_000,
            },
            move || clock_for_scheduler.load(Ordering::SeqCst),
        )
        .expect("scheduler");
        let mut target = sample_target("retry-target", Some(5));
        target.last_synced_at = Some(100_000);
        scheduler.replace_targets(&[target]);
        let mut should_fail = true;

        let first = scheduler.run_due_once(|_| {
            Err(RuntimeError::InvalidArgument(
                "secret-token-must-not-enter-status".to_owned(),
            ))
        });
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].error_code(), Some("INVALID_ARGUMENT"));
        assert_eq!(first[0].next_run_at_ms, Some(1_001_000));
        let status = scheduler.target_status("retry-target").expect("status");
        assert_eq!(status.consecutive_failures, 1);
        assert!(!status.retry_exhausted);
        assert_eq!(status.last_error_code.as_deref(), Some("INVALID_ARGUMENT"));
        assert!(!format!("{status:?}").contains("secret-token"));

        clock.store(1_001_000, Ordering::SeqCst);
        let second = scheduler
            .run_due_once(|_| Err(RuntimeError::Internal("another-secret-value".to_owned())));
        assert_eq!(second[0].next_run_at_ms, Some(1_003_000));

        clock.store(1_003_000, Ordering::SeqCst);
        let third = scheduler
            .run_due_once(|_| Err(RuntimeError::Internal("third-secret-value".to_owned())));
        assert_eq!(third[0].next_run_at_ms, Some(1_303_000));
        let exhausted = scheduler.target_status("retry-target").expect("status");
        assert_eq!(exhausted.consecutive_failures, 3);
        assert!(exhausted.retry_exhausted);

        clock.store(1_302_999, Ordering::SeqCst);
        assert!(scheduler.due_target_ids().is_empty());
        clock.store(1_303_000, Ordering::SeqCst);
        let fourth = scheduler.run_due_once(|_| {
            should_fail = false;
            Ok(dummy_run("retry-target", 1_303_000))
        });
        assert!(fourth[0].result.is_ok());
        assert_eq!(fourth[0].next_run_at_ms, Some(1_603_000));
        let recovered = scheduler.target_status("retry-target").expect("status");
        assert_eq!(recovered.consecutive_failures, 0);
        assert!(!recovered.retry_exhausted);
        assert_eq!(recovered.last_error_code, None);
        assert_eq!(recovered.last_run_at_ms, Some(1_303_000));
        assert!(!should_fail);
    }

    #[test]
    fn scheduler_rejects_overlapping_runs_for_the_same_target() {
        let clock = Arc::new(AtomicI64::new(2_000_000));
        let clock_for_scheduler = Arc::clone(&clock);
        let scheduler = SyncScheduler::with_clock(SyncSchedulerOptions::default(), move || {
            clock_for_scheduler.load(Ordering::SeqCst)
        })
        .expect("scheduler");
        let mut target = sample_target("mutex-target", Some(5));
        target.last_synced_at = Some(100_000);
        scheduler.replace_targets(&[target]);

        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let worker_scheduler = scheduler.clone();
        let worker = std::thread::spawn(move || {
            worker_scheduler.run_target_now("mutex-target", |_| {
                started_tx.send(()).expect("signal start");
                release_rx.recv().expect("release callback");
                Ok(dummy_run("mutex-target", 2_000_000))
            })
        });
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("callback starts");
        let running = scheduler.target_status("mutex-target").expect("status");
        assert!(running.running);
        assert_eq!(running.next_run_at_ms, None);
        let overlap = scheduler.run_target_now("mutex-target", |_| {
            panic!("overlapping callback must not run")
        });
        assert!(matches!(overlap, Err(SyncSchedulerError::Busy)));

        release_tx.send(()).expect("release");
        let result = worker.join().expect("worker joins").expect("outer ok");
        assert!(result.is_ok());
        let finished = scheduler.target_status("mutex-target").expect("status");
        assert!(!finished.running);
        assert_eq!(finished.next_run_at_ms, Some(2_300_000));
        assert_eq!(finished.last_run_at_ms, Some(2_000_000));
    }

    #[test]
    fn background_scheduler_runs_due_targets_and_stops_without_rescheduling() {
        let now = 5_000_000;
        let clock = Arc::new(AtomicI64::new(now));
        let clock_for_scheduler = Arc::clone(&clock);
        let scheduler = SyncScheduler::with_clock(SyncSchedulerOptions::default(), move || {
            clock_for_scheduler.load(Ordering::SeqCst)
        })
        .expect("scheduler");
        let mut target = sample_target("background-target", Some(5));
        target.last_synced_at = Some(100_000);
        scheduler.replace_targets(&[target]);

        let calls = Arc::new(AtomicUsize::new(0));
        let callback_calls = Arc::clone(&calls);
        let (tx, rx) = mpsc::channel();
        let handle = scheduler
            .spawn_background(move |target| {
                callback_calls.fetch_add(1, Ordering::SeqCst);
                tx.send(target.id.clone()).expect("send attempt");
                Ok(dummy_run(&target.id, now))
            })
            .expect("spawn scheduler");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5))
                .expect("background attempt"),
            "background-target"
        );
        handle.stop();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(scheduler.is_stopped());
        let stopped = scheduler
            .target_status("background-target")
            .expect("stopped status");
        assert!(!stopped.running);
        assert_eq!(stopped.next_run_at_ms, None);
        assert!(scheduler.due_target_ids().is_empty());
        assert!(matches!(
            scheduler.run_target_now("background-target", |_| {
                Ok(dummy_run("background-target", now))
            }),
            Err(SyncSchedulerError::Stopped)
        ));
        let debug = format!("{scheduler:?}");
        assert!(!debug.contains("scheduler-secret-passphrase"));
        assert!(debug.contains("stopped: true"));
    }

    #[test]
    fn scheduler_validates_retry_configuration() {
        assert_eq!(
            SyncScheduler::new(SyncSchedulerOptions {
                max_attempts: 0,
                ..SyncSchedulerOptions::default()
            })
            .expect_err("zero attempts")
            .code(),
            "INVALID_ARGUMENT"
        );
        assert_eq!(
            SyncScheduler::new(SyncSchedulerOptions {
                base_backoff_ms: 5_000,
                max_backoff_ms: 1_000,
                ..SyncSchedulerOptions::default()
            })
            .expect_err("max below base")
            .code(),
            "INVALID_ARGUMENT"
        );
    }

    #[derive(Default)]
    struct MockRemoteState {
        data: Option<Vec<u8>>,
        version: u64,
        methods: Vec<String>,
    }

    struct MockWebDav {
        address: SocketAddr,
        state: Arc<Mutex<MockRemoteState>>,
        stop: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl MockWebDav {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock webdav");
            let address = listener.local_addr().expect("mock address");
            let state = Arc::new(Mutex::new(MockRemoteState::default()));
            let stop = Arc::new(AtomicBool::new(false));
            let thread_state = Arc::clone(&state);
            let thread_stop = Arc::clone(&stop);
            let handle = std::thread::spawn(move || {
                while !thread_stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            if thread_stop.load(Ordering::Relaxed) {
                                break;
                            }
                            let _ = handle_mock_request(stream, &thread_state);
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                address,
                state,
                stop,
                handle: Some(handle),
            }
        }

        fn endpoint(&self) -> String {
            format!("http://{}/orbitdesk/sync.json", self.address)
        }

        fn methods(&self) -> Vec<String> {
            self.state.lock().expect("state").methods.clone()
        }

        fn data(&self) -> Vec<u8> {
            self.state
                .lock()
                .expect("state")
                .data
                .clone()
                .expect("remote data")
        }
    }

    impl Drop for MockWebDav {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            let _ = TcpStream::connect(self.address);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn handle_mock_request(
        mut stream: TcpStream,
        state: &Arc<Mutex<MockRemoteState>>,
    ) -> std::io::Result<()> {
        stream.set_nonblocking(false)?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        let mut bytes = Vec::new();
        let header_end = loop {
            if let Some(index) = find_bytes(&bytes, b"\r\n\r\n") {
                break index;
            }
            let mut buffer = [0_u8; 4096];
            let read = stream.read(&mut buffer)?;
            if read == 0 {
                return Ok(());
            }
            bytes.extend_from_slice(&buffer[..read]);
        };
        let head = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
        let mut lines = head.lines();
        let method = lines
            .next()
            .and_then(|line| line.split_whitespace().next())
            .unwrap_or_default()
            .to_ascii_uppercase();
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
            }
        }
        let content_length = headers
            .get("content-length")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        let body_start = header_end + 4;
        while bytes.len() < body_start + content_length {
            let mut buffer = [0_u8; 8192];
            let read = stream.read(&mut buffer)?;
            if read == 0 {
                return Ok(());
            }
            bytes.extend_from_slice(&buffer[..read]);
        }
        let body = bytes[body_start..body_start + content_length].to_vec();
        let mut state = state.lock().expect("mock state");
        state.methods.push(method.clone());
        match method.as_str() {
            "HEAD" => write_mock_response(&mut stream, 200, "OK", &[], &[]),
            "GET" => match state.data.as_ref() {
                Some(data) => {
                    let etag = format!("\"v{}\"", state.version);
                    write_mock_response(&mut stream, 200, "OK", &[("ETag", etag.as_str())], data)
                }
                None => write_mock_response(&mut stream, 404, "Not Found", &[], &[]),
            },
            "PUT" => {
                let current_etag = format!("\"v{}\"", state.version);
                let precondition_failed = headers
                    .get("if-none-match")
                    .is_some_and(|value| value == "*" && state.data.is_some())
                    || headers.get("if-match").is_some_and(|value| {
                        state.data.is_some() && value.as_str() != current_etag
                    });
                if precondition_failed {
                    write_mock_response(&mut stream, 412, "Precondition Failed", &[], &[])
                } else {
                    state.version = state.version.saturating_add(1);
                    state.data = Some(body);
                    let etag = format!("\"v{}\"", state.version);
                    write_mock_response(&mut stream, 200, "OK", &[("ETag", etag.as_str())], &[])
                }
            }
            _ => write_mock_response(&mut stream, 405, "Method Not Allowed", &[], &[]),
        }
    }

    fn write_mock_response(
        stream: &mut TcpStream,
        status: u16,
        reason: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> std::io::Result<()> {
        let mut response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (name, value) in headers {
            response.push_str(&format!("{name}: {value}\r\n"));
        }
        response.push_str("\r\n");
        stream.write_all(response.as_bytes())?;
        stream.write_all(body)?;
        stream.flush()
    }

    fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    #[test]
    fn webdav_target_tests_connects_and_syncs_encrypted_payload() {
        let server = MockWebDav::start();
        let first_temp = tempfile::tempdir().expect("first tempdir");
        let first = NativeRuntime::open(RuntimePaths::for_data_dir(first_temp.path()))
            .expect("first runtime");
        first
            .create_node_blocking(machine("Encrypted WebDAV Node", "192.0.2.55"))
            .expect("create node");
        let config = SyncTargetConfig {
            id: String::new(),
            name: "Local Mock WebDAV".to_owned(),
            provider: SyncProviderConfig::WebDav {
                endpoint: server.endpoint(),
                username: None,
                password: None,
                allow_insecure_http: true,
                timeout_secs: 5,
            },
            passphrase: "sync-pass-123".to_owned(),
            mode: SyncMode::Bidirectional,
            scopes: machine_scopes(),
            enabled: true,
            interval_minutes: None,
            last_synced_at: None,
            last_result: None,
            last_conflicts: None,
            last_conflict_details: Vec::new(),
        };
        let target = first
            .save_sync_target_blocking(config)
            .expect("save target")
            .remove(0);
        first
            .test_sync_target_blocking(&target)
            .expect("test connection");
        assert!(server.methods().iter().any(|method| method == "HEAD"));

        let result = first.sync_target_blocking(&target.id).expect("first sync");
        assert!(result.pushed);
        assert!(result.pulled);
        assert!(result.conflicts.is_empty());
        assert!(result.attempts >= 1);
        assert_eq!(result.applied.machines, 1);

        let remote = server.data();
        let remote_text = String::from_utf8_lossy(&remote);
        assert!(!remote_text.contains("Encrypted WebDAV Node"));
        assert!(!remote_text.contains("192.0.2.55"));
        let envelope: SyncEnvelope = serde_json::from_slice(&remote).expect("sync envelope");
        let document =
            decrypt_sync_document(&envelope, "sync-pass-123").expect("decrypt remote document");
        assert!(
            document
                .records
                .iter()
                .any(|record| record.collection == "machines")
        );
        let stored = first.list_sync_targets_blocking().expect("stored targets");
        assert!(stored[0].last_synced_at.is_some());
        assert_eq!(stored[0].last_conflicts, Some(0));
        assert!(
            stored[0]
                .last_result
                .as_deref()
                .is_some_and(|result| result.contains("双向完成"))
        );

        let second_temp = tempfile::tempdir().expect("second tempdir");
        let second = NativeRuntime::open(RuntimePaths::for_data_dir(second_temp.path()))
            .expect("second runtime");
        let mut second_config = target.clone();
        second_config.id.clear();
        second_config.name = "Second device WebDAV".to_owned();
        second_config.last_synced_at = None;
        second_config.last_result = None;
        second_config.last_conflicts = None;
        let second_target = second
            .save_sync_target_blocking(second_config)
            .expect("save second target")
            .remove(0);
        let pulled = second
            .sync_target_blocking(&second_target.id)
            .expect("second sync");
        assert_eq!(pulled.applied.machines, 1);
        assert!(!pulled.pushed);
        let nodes = second.list_nodes_blocking().expect("second nodes");
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].name, "Encrypted WebDAV Node");
        assert_eq!(nodes[0].host, "192.0.2.55");
        assert!(!nodes[0].has_credential);
    }

    #[test]
    fn managed_backups_create_restore_retain_and_delete() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        runtime
            .create_node_blocking(machine("Managed Backup Node", "192.0.2.10"))
            .expect("create backup node");
        let policy = BackupRetentionPolicy {
            max_count: 2,
            max_total_bytes: 64 * 1024 * 1024,
            max_age_days: 30,
        };
        assert_eq!(
            runtime
                .save_managed_backup_policy_blocking(policy)
                .expect("save policy"),
            policy
        );
        assert_eq!(
            runtime
                .managed_backup_policy_blocking()
                .expect("load policy"),
            policy
        );

        let first = runtime
            .create_managed_backup_blocking("managed-pass-123")
            .expect("first managed backup");
        assert!(first.name.ends_with(".orbitbackup"));
        assert!(first.size_bytes > 0);
        assert!(first.validation.is_valid());
        assert!(first.validation.status_label().contains("完整性校验通过"));
        assert_eq!(first.validation.sha256().map(str::len), Some(64));
        let first_path = runtime
            .managed_backup_directory_blocking()
            .join(&first.name);
        assert!(first_path.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&first_path)
                .expect("backup metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert_eq!(
            runtime.list_managed_backups_blocking().expect("list"),
            vec![first.clone()]
        );
        assert_eq!(
            runtime
                .validate_managed_backup_blocking(&first.name)
                .expect("validate managed backup"),
            first
        );

        runtime
            .create_node_blocking(machine("After Managed Backup", "192.0.2.11"))
            .expect("create after backup");
        assert_eq!(runtime.list_nodes_blocking().expect("nodes").len(), 2);
        let wrong = runtime
            .restore_managed_backup_blocking(&first.name, "wrong-managed-pass")
            .expect_err("wrong managed backup password");
        assert_eq!(wrong.code(), "BACKUP_AUTH_FAILED");
        assert_eq!(runtime.list_nodes_blocking().expect("nodes").len(), 2);

        let restored = runtime
            .restore_managed_backup_blocking(&first.name, "managed-pass-123")
            .expect("restore managed backup");
        assert!(restored.status.is_open());
        assert!(restored.recovery_path.is_file());
        let nodes = runtime.list_nodes_blocking().expect("restored nodes");
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].name, "Managed Backup Node");
        assert_eq!(
            runtime
                .managed_backup_policy_blocking()
                .expect("restored policy"),
            policy
        );

        let second = runtime
            .create_managed_backup_blocking("managed-pass-123")
            .expect("second managed backup");
        let third = runtime
            .create_managed_backup_blocking("managed-pass-123")
            .expect("third managed backup");
        assert_ne!(second.name, third.name);
        assert_eq!(runtime.list_managed_backups_blocking().unwrap().len(), 3);

        let single_policy = BackupRetentionPolicy {
            max_count: 1,
            max_total_bytes: policy.max_total_bytes,
            max_age_days: 3650,
        };
        let report = runtime
            .prune_managed_backups_blocking(single_policy)
            .expect("prune");
        assert_eq!(report.removed.len(), 2);
        assert!(report.failed.is_empty());
        assert!(report.removed_bytes > 0);
        let remaining = runtime.list_managed_backups_blocking().expect("remaining");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].name, third.name);
        assert!(
            runtime
                .delete_managed_backup_blocking(&remaining[0].name)
                .expect("delete managed backup")
        );
        assert!(
            !runtime
                .delete_managed_backup_blocking(&remaining[0].name)
                .unwrap()
        );
        assert!(runtime.list_managed_backups_blocking().unwrap().is_empty());
        let missing = runtime
            .validate_managed_backup_blocking(&first.name)
            .expect("missing backup returns validation state");
        assert!(!missing.validation.is_valid());
        assert!(
            missing
                .validation
                .failure_reason()
                .is_some_and(|reason| reason.contains("缺失"))
        );

        runtime
            .update_settings_blocking(|settings| {
                settings.extra.insert(
                    MANAGED_BACKUP_POLICY_SETTING_KEY.to_owned(),
                    json!({"max_count": "not-a-number"}),
                );
            })
            .expect("corrupt policy");
        assert_eq!(
            runtime
                .managed_backup_policy_blocking()
                .expect_err("malformed policy")
                .code(),
            "INVALID_ARGUMENT"
        );
    }

    #[test]
    fn managed_backup_validation_detects_tampering_missing_and_truncated_files() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let backup = runtime
            .create_managed_backup_blocking("validation-pass-123")
            .expect("create backup");
        let directory = runtime.managed_backup_directory_blocking();
        let path = directory.join(&backup.name);

        let mut envelope: Value =
            serde_json::from_slice(&fs::read(&path).expect("read backup")).expect("backup json");
        envelope["appVersion"] = Value::String("tampered-version".to_owned());
        fs::write(
            &path,
            serde_json::to_vec(&envelope).expect("serialize tampered envelope"),
        )
        .expect("write tampered envelope");
        let tampered = runtime
            .list_managed_backups_blocking()
            .expect("list tampered backup");
        assert_eq!(tampered.len(), 1);
        assert!(!tampered[0].validation.is_valid());
        assert!(
            tampered[0]
                .validation
                .failure_reason()
                .is_some_and(|reason| reason.contains("完整性校验失败"))
        );

        let corrupt_name = "corrupt.orbitbackup".to_owned();
        fs::write(directory.join(&corrupt_name), b"{truncated").expect("write corrupt backup");
        let listed = runtime
            .list_managed_backups_blocking()
            .expect("corrupt backup listed without crash");
        let corrupt = listed
            .iter()
            .find(|backup| backup.name == corrupt_name)
            .expect("corrupt backup row");
        assert!(!corrupt.validation.is_valid());
        assert!(
            corrupt
                .validation
                .failure_reason()
                .is_some_and(|reason| reason.contains("备份"))
        );

        assert!(
            runtime
                .delete_managed_backup_blocking(&corrupt_name)
                .expect("delete corrupt backup")
        );
        assert!(
            runtime
                .delete_managed_backup_blocking(&backup.name)
                .expect("delete tampered backup")
        );
        let missing = runtime
            .validate_managed_backup_blocking(&backup.name)
            .expect("missing backup validation");
        assert_eq!(missing.size_bytes, 0);
        assert!(
            missing
                .validation
                .failure_reason()
                .is_some_and(|reason| reason.contains("缺失"))
        );
        assert!(
            runtime
                .validate_managed_backup_blocking("../escape.orbitbackup")
                .is_err()
        );
    }
}

#[cfg(test)]
mod git_sync_provider_tests {
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use orbit_sync::{SyncEnvelope, decrypt_sync_document};
    use serde_json::{Value, json};

    use super::{
        NativeRuntime, SYNC_TARGETS_SETTING_KEY, SyncMode, SyncProviderConfig, SyncProviderKind,
        SyncScopes, SyncTargetConfig,
    };
    use crate::{RuntimeError, RuntimePaths};

    #[derive(Clone, Debug)]
    struct CapturedRequest {
        method: String,
        path: String,
        headers: BTreeMap<String, String>,
        body: Vec<u8>,
    }

    #[derive(Clone)]
    struct MockResponse {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    impl MockResponse {
        fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
            Self {
                status,
                headers: Vec::new(),
                body: body.into(),
            }
        }
    }

    struct SequenceServer {
        address: SocketAddr,
        requests: Arc<Mutex<Vec<CapturedRequest>>>,
        stop: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl SequenceServer {
        fn start(responses: Vec<MockResponse>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let address = listener.local_addr().expect("address");
            listener.set_nonblocking(true).expect("nonblocking");
            let requests = Arc::new(Mutex::new(Vec::new()));
            let captured = Arc::clone(&requests);
            let stop = Arc::new(AtomicBool::new(false));
            let stop_flag = Arc::clone(&stop);
            let responses = Arc::new(responses);
            let cursor = Arc::new(AtomicUsize::new(0));
            let handle = thread::spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            if let Ok(request) = read_request(stream.try_clone().expect("clone")) {
                                captured.lock().expect("requests").push(request);
                                let index = cursor.fetch_add(1, Ordering::Relaxed);
                                let response = responses
                                    .get(index)
                                    .or_else(|| responses.last())
                                    .cloned()
                                    .unwrap_or_else(|| MockResponse::new(500, Vec::new()));
                                write_response(stream, response);
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                address,
                requests,
                stop,
                handle: Some(handle),
            }
        }

        fn base_url(&self) -> String {
            format!("http://{}", self.address)
        }

        fn requests(&self) -> Vec<CapturedRequest> {
            self.requests.lock().expect("requests").clone()
        }
    }

    impl Drop for SequenceServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn read_request(mut stream: TcpStream) -> std::io::Result<CapturedRequest> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 8_192];
        let header_end = loop {
            let read = stream.read(&mut buffer)?;
            if read == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "request ended",
                ));
            }
            bytes.extend_from_slice(&buffer[..read]);
            if let Some(index) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                break index + 4;
            }
        };
        let header_text = String::from_utf8_lossy(&bytes[..header_end]);
        let mut lines = header_text.split("\r\n");
        let request_line = lines.next().unwrap_or_default();
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_owned();
        let path = parts.next().unwrap_or_default().to_owned();
        let mut headers = BTreeMap::new();
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
            }
        }
        let content_length = headers
            .get("content-length")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        while bytes.len() < header_end + content_length {
            let read = stream.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..read]);
        }
        Ok(CapturedRequest {
            method,
            path,
            headers,
            body: bytes[header_end..].to_vec(),
        })
    }

    fn write_response(mut stream: TcpStream, response: MockResponse) {
        let mut headers = response.headers;
        headers.push(("Content-Length".to_owned(), response.body.len().to_string()));
        headers.push(("Connection".to_owned(), "close".to_owned()));
        let mut bytes = format!("HTTP/1.1 {}\r\n", response.status).into_bytes();
        for (name, value) in headers {
            bytes.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
        }
        bytes.extend_from_slice(b"\r\n");
        bytes.extend_from_slice(&response.body);
        let _ = stream.write_all(&bytes);
        let _ = stream.flush();
    }

    fn decode_base64(value: &str) -> Vec<u8> {
        fn digit(byte: u8) -> Option<u8> {
            match byte {
                b'A'..=b'Z' => Some(byte - b'A'),
                b'a'..=b'z' => Some(byte - b'a' + 26),
                b'0'..=b'9' => Some(byte - b'0' + 52),
                b'+' => Some(62),
                b'/' => Some(63),
                _ => None,
            }
        }
        let bytes = value.as_bytes();
        let mut output = Vec::with_capacity(bytes.len().saturating_mul(3) / 4);
        let (chunks, remainder) = bytes.as_chunks::<4>();
        assert!(remainder.is_empty());
        for chunk in chunks {
            let first = digit(chunk[0]).expect("base64 digit");
            let second = digit(chunk[1]).expect("base64 digit");
            output.push((first << 2) | (second >> 4));
            if chunk[2] != b'=' {
                let third = digit(chunk[2]).expect("base64 digit");
                output.push((second << 4) | (third >> 2));
                if chunk[3] != b'=' {
                    let fourth = digit(chunk[3]).expect("base64 digit");
                    output.push((third << 6) | fourth);
                }
            }
        }
        output
    }

    fn target_with_provider(
        id: &str,
        name: &str,
        provider: SyncProviderConfig,
    ) -> SyncTargetConfig {
        SyncTargetConfig {
            id: id.to_owned(),
            name: name.to_owned(),
            provider,
            passphrase: "runtime-git-passphrase".to_owned(),
            mode: SyncMode::Bidirectional,
            scopes: SyncScopes::safe_default(),
            enabled: true,
            interval_minutes: None,
            last_synced_at: None,
            last_result: None,
            last_conflicts: None,
            last_conflict_details: Vec::new(),
        }
    }

    fn gitea_provider(endpoint: &str) -> SyncProviderConfig {
        SyncProviderConfig::Gitea {
            endpoint: endpoint.to_owned(),
            token: "runtime-gitea-secret-token".to_owned(),
            owner: "alice".to_owned(),
            repo: "orbitdesk".to_owned(),
            file_path: "sync/state.json".to_owned(),
            branch: "main".to_owned(),
            allow_insecure_http: true,
            timeout_secs: 5,
        }
    }

    fn gitlab_provider(endpoint: &str) -> SyncProviderConfig {
        SyncProviderConfig::GitLab {
            endpoint: endpoint.to_owned(),
            token: "runtime-gitlab-secret-token".to_owned(),
            project: "group/subgroup/project".to_owned(),
            file_path: "sync/state.json".to_owned(),
            branch: "sync/stable".to_owned(),
            allow_insecure_http: true,
            timeout_secs: 5,
        }
    }

    fn gitee_provider(endpoint: &str) -> SyncProviderConfig {
        SyncProviderConfig::Gitee {
            endpoint: endpoint.to_owned(),
            token: "runtime-gitee-secret-token".to_owned(),
            owner: "alice".to_owned(),
            repo: "orbitdesk".to_owned(),
            file_path: "sync/state.json".to_owned(),
            branch: "main".to_owned(),
            allow_insecure_http: true,
            timeout_secs: 5,
        }
    }

    fn cnb_provider(endpoint: &str) -> SyncProviderConfig {
        SyncProviderConfig::Cnb {
            endpoint: endpoint.to_owned(),
            token: "runtime-cnb-secret-token".to_owned(),
            project: "team/orbitdesk".to_owned(),
            file_path: "sync/state.json".to_owned(),
            branch: "main".to_owned(),
            allow_insecure_http: true,
            timeout_secs: 5,
        }
    }

    #[test]
    fn git_sync_targets_encrypt_roundtrip_and_redact_secrets() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let gitea = target_with_provider(
            "gitea-target",
            "Gitea Encrypted Target",
            gitea_provider("https://gitea.example.com"),
        );
        let gitlab = target_with_provider(
            "gitlab-target",
            "GitLab Encrypted Target",
            gitlab_provider("https://gitlab.example.com"),
        );
        let gitee = target_with_provider(
            "gitee-target",
            "Gitee Encrypted Target",
            gitee_provider("https://gitee.example.com"),
        );
        let cnb = target_with_provider(
            "cnb-target",
            "CNB Encrypted Target",
            cnb_provider("https://cnb.example.com"),
        );
        runtime
            .save_sync_target_blocking(gitea.clone())
            .expect("save gitea");
        runtime
            .save_sync_target_blocking(gitlab.clone())
            .expect("save gitlab");
        runtime
            .save_sync_target_blocking(gitee.clone())
            .expect("save gitee");
        runtime
            .save_sync_target_blocking(cnb.clone())
            .expect("save cnb");

        let settings = runtime.settings_blocking().expect("settings");
        let encoded = settings
            .extra
            .get(SYNC_TARGETS_SETTING_KEY)
            .and_then(Value::as_str)
            .expect("encrypted targets");
        for secret in [
            "runtime-gitea-secret-token",
            "runtime-gitlab-secret-token",
            "runtime-gitee-secret-token",
            "runtime-cnb-secret-token",
            "runtime-git-passphrase",
            "Gitea Encrypted Target",
            "GitLab Encrypted Target",
            "Gitee Encrypted Target",
            "CNB Encrypted Target",
            "gitlab",
        ] {
            assert!(
                !encoded.contains(secret),
                "encrypted setting leaked {secret}"
            );
        }

        let loaded = runtime.list_sync_targets_blocking().expect("list targets");
        assert_eq!(
            loaded,
            vec![gitea.clone(), gitlab.clone(), gitee.clone(), cnb.clone()]
        );
        for target in &loaded {
            let debug = format!("{target:?}");
            assert!(debug.contains("[REDACTED]"));
            assert!(!debug.contains("runtime-gitea-secret-token"));
            assert!(!debug.contains("runtime-gitlab-secret-token"));
            assert!(!debug.contains("runtime-gitee-secret-token"));
            assert!(!debug.contains("runtime-cnb-secret-token"));
            assert!(!debug.contains("runtime-git-passphrase"));
        }
        assert_eq!(gitea.provider_kind(), SyncProviderKind::Gitea);
        assert_eq!(gitlab.provider_kind(), SyncProviderKind::GitLab);
        assert_eq!(gitee.provider_kind(), SyncProviderKind::Gitee);
        assert_eq!(cnb.provider_kind(), SyncProviderKind::Cnb);
        assert_eq!(gitea.provider_kind().as_str(), "gitea");
        assert_eq!(gitlab.provider_kind().as_str(), "gitlab");
        assert_eq!(gitee.provider_kind().as_str(), "gitee");
        assert_eq!(cnb.provider_kind().as_str(), "cnb");
    }

    #[test]
    fn legacy_configs_and_git_provider_defaults_remain_compatible() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let legacy_targets = json!([
            {
                "id": "legacy-webdav",
                "name": "Legacy WebDAV",
                "provider": {
                    "kind": "web_dav",
                    "endpoint": "https://dav.example.com/workspace.json"
                },
                "passphrase": "legacy-passphrase",
                "scopes": {
                    "machines": true,
                    "settings": true,
                    "snippets": false,
                    "notes": false,
                    "proxies": false,
                    "forwards": false,
                    "known_hosts": false,
                    "ai": false,
                    "workspace": false,
                    "credentials": false
                }
            },
            {
                "id": "legacy-gist",
                "name": "Legacy Gist",
                "provider": {
                    "kind": "git_hub_gist",
                    "token": "legacy-gist-token",
                    "filename": "orbitdesk-sync.json"
                },
                "passphrase": "legacy-passphrase",
                "scopes": {
                    "machines": true,
                    "settings": false,
                    "snippets": false,
                    "notes": false,
                    "proxies": false,
                    "forwards": false,
                    "known_hosts": false,
                    "ai": false,
                    "workspace": false,
                    "credentials": false
                }
            }
        ]);
        let codec = runtime.ai_codec().expect("codec");
        let encrypted = codec
            .encrypt(&serde_json::to_string(&legacy_targets).expect("legacy json"))
            .expect("encrypt legacy");
        runtime
            .update_settings_blocking(move |settings| {
                settings.extra.insert(
                    SYNC_TARGETS_SETTING_KEY.to_owned(),
                    Value::String(encrypted.clone()),
                );
            })
            .expect("store legacy");
        let loaded = runtime
            .list_sync_targets_blocking()
            .expect("legacy targets");
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].provider_kind(), SyncProviderKind::WebDav);
        assert_eq!(loaded[1].provider_kind(), SyncProviderKind::GitHubGist);

        let gitea: SyncTargetConfig = serde_json::from_value(json!({
            "id": "gitea-default-branch",
            "name": "Gitea default",
            "provider": {
                "kind": "gitea",
                "endpoint": "https://gitea.example.com",
                "token": "token",
                "owner": "alice",
                "repo": "orbitdesk",
                "file_path": "sync/state.json"
            },
            "passphrase": "legacy-passphrase"
        }))
        .expect("gitea defaults");
        let SyncProviderConfig::Gitea {
            branch,
            timeout_secs,
            allow_insecure_http,
            ..
        } = gitea.provider
        else {
            panic!("expected gitea");
        };
        assert_eq!(branch, "main");
        assert_eq!(timeout_secs, 30);
        assert!(!allow_insecure_http);

        let gitlab: SyncTargetConfig = serde_json::from_value(json!({
            "id": "gitlab-default-branch",
            "name": "GitLab default",
            "provider": {
                "kind": "gitlab",
                "endpoint": "https://gitlab.example.com",
                "token": "token",
                "project": "group/project",
                "file_path": "sync/state.json"
            },
            "passphrase": "legacy-passphrase"
        }))
        .expect("gitlab defaults");
        match gitlab.provider {
            SyncProviderConfig::GitLab { branch, .. } => assert_eq!(branch, "main"),
            other => panic!("expected gitlab, got {other:?}"),
        }

        let gitee: SyncTargetConfig = serde_json::from_value(json!({
            "id": "gitee-default-branch",
            "name": "Gitee default",
            "provider": {
                "kind": "gitee",
                "endpoint": "https://gitee.com",
                "token": "token",
                "owner": "alice",
                "repo": "orbitdesk",
                "file_path": "sync/state.json"
            },
            "passphrase": "legacy-passphrase"
        }))
        .expect("gitee defaults");
        match gitee.provider {
            SyncProviderConfig::Gitee {
                branch,
                timeout_secs,
                ..
            } => {
                assert_eq!(branch, "main");
                assert_eq!(timeout_secs, 30);
            }
            other => panic!("expected gitee, got {other:?}"),
        }

        let cnb: SyncTargetConfig = serde_json::from_value(json!({
            "id": "cnb-default-branch",
            "name": "CNB default",
            "provider": {
                "kind": "cnb",
                "endpoint": "https://cnb.cool",
                "token": "token",
                "project": "team/orbitdesk",
                "file_path": "sync/state.json"
            },
            "passphrase": "legacy-passphrase"
        }))
        .expect("cnb defaults");
        match cnb.provider {
            SyncProviderConfig::Cnb {
                branch,
                timeout_secs,
                ..
            } => {
                assert_eq!(branch, "main");
                assert_eq!(timeout_secs, 30);
            }
            other => panic!("expected cnb, got {other:?}"),
        }
    }

    #[test]
    fn invalid_git_provider_fields_are_rejected_before_saving() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let invalid_gitea = [
            target_with_provider(
                "bad-path",
                "Bad Gitea Path",
                SyncProviderConfig::Gitea {
                    endpoint: "https://gitea.example.com".to_owned(),
                    token: "token".to_owned(),
                    owner: "alice".to_owned(),
                    repo: "repo".to_owned(),
                    file_path: "../escape.json".to_owned(),
                    branch: "main".to_owned(),
                    allow_insecure_http: false,
                    timeout_secs: 30,
                },
            ),
            target_with_provider(
                "bad-branch",
                "Bad Gitea Branch",
                SyncProviderConfig::Gitea {
                    endpoint: "https://gitea.example.com".to_owned(),
                    token: "token".to_owned(),
                    owner: "alice".to_owned(),
                    repo: "repo".to_owned(),
                    file_path: "sync/state.json".to_owned(),
                    branch: "feature..bad".to_owned(),
                    allow_insecure_http: false,
                    timeout_secs: 30,
                },
            ),
            target_with_provider(
                "bad-http",
                "Bad Gitea HTTP",
                SyncProviderConfig::Gitea {
                    endpoint: "http://gitea.example.com".to_owned(),
                    token: "token".to_owned(),
                    owner: "alice".to_owned(),
                    repo: "repo".to_owned(),
                    file_path: "sync/state.json".to_owned(),
                    branch: "main".to_owned(),
                    allow_insecure_http: false,
                    timeout_secs: 30,
                },
            ),
        ];
        for target in invalid_gitea {
            assert!(runtime.save_sync_target_blocking(target).is_err());
        }
        let mut invalid_gitlab = target_with_provider(
            "bad-project",
            "Bad GitLab Project",
            gitlab_provider("https://gitlab.example.com"),
        );
        if let SyncProviderConfig::GitLab { project, .. } = &mut invalid_gitlab.provider {
            *project = "group/../project".to_owned();
        }
        assert!(runtime.save_sync_target_blocking(invalid_gitlab).is_err());
        let mut invalid_gitee_path = target_with_provider(
            "bad-gitee-path",
            "Bad Gitee Path",
            gitee_provider("https://gitee.com"),
        );
        if let SyncProviderConfig::Gitee { file_path, .. } = &mut invalid_gitee_path.provider {
            *file_path = "../escape.json".to_owned();
        }
        assert!(
            runtime
                .save_sync_target_blocking(invalid_gitee_path)
                .is_err()
        );
        let mut invalid_cnb_project = target_with_provider(
            "bad-cnb-project",
            "Bad CNB Project",
            cnb_provider("https://cnb.cool"),
        );
        if let SyncProviderConfig::Cnb { project, .. } = &mut invalid_cnb_project.provider {
            *project = "single-segment".to_owned();
        }
        assert!(
            runtime
                .save_sync_target_blocking(invalid_cnb_project)
                .is_err()
        );
        assert!(
            runtime
                .list_sync_targets_blocking()
                .expect("targets")
                .is_empty()
        );
    }

    #[test]
    fn runtime_dispatches_gitea_push_sync_and_keeps_payload_encrypted() {
        let server = SequenceServer::start(vec![
            MockResponse::new(200, br#"{"id":1}"#.to_vec()),
            MockResponse::new(404, Vec::new()),
            MockResponse::new(201, br#"{"content":{"sha":"runtime-sha-1"}}"#.to_vec()),
        ]);
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let mut config = target_with_provider(
            "runtime-gitea",
            "Runtime Gitea",
            gitea_provider(&server.base_url()),
        );
        config.mode = SyncMode::PushOnly;
        config.scopes = SyncScopes {
            machines: false,
            settings: true,
            snippets: false,
            notes: false,
            proxies: false,
            forwards: false,
            known_hosts: false,
            ai: false,
            workspace: false,
            credentials: false,
        };
        let saved = runtime
            .save_sync_target_blocking(config)
            .expect("save target")
            .remove(0);
        runtime
            .test_sync_target_blocking(&saved)
            .expect("test connection");
        let result = runtime.sync_target_blocking(&saved.id).expect("gitea sync");
        assert!(!result.pulled);
        assert!(result.pushed);
        assert_eq!(result.remote_id.as_deref(), Some("runtime-sha-1"));

        let requests = server.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[0].method, "GET");
        assert_eq!(requests[1].method, "GET");
        assert_eq!(requests[2].method, "POST");
        assert_eq!(requests[0].path, "/api/v1/repos/alice/orbitdesk");
        assert_eq!(
            requests[1].path,
            "/api/v1/repos/alice/orbitdesk/contents/sync%2Fstate.json?ref=main"
        );
        assert_eq!(
            requests[2].path,
            "/api/v1/repos/alice/orbitdesk/contents/sync%2Fstate.json"
        );
        for request in &requests {
            assert_eq!(
                request.headers.get("authorization").map(String::as_str),
                Some("token runtime-gitea-secret-token")
            );
        }
        let body: Value = serde_json::from_slice(&requests[2].body).expect("push body");
        assert_eq!(body["branch"], "main");
        assert_eq!(body["message"], "OrbitDesk encrypted sync");
        let encrypted = decode_base64(body["content"].as_str().expect("base64 content"));
        let text = String::from_utf8_lossy(&encrypted);
        assert!(!text.contains("runtime-git-passphrase"));
        assert!(!text.contains("autoRefresh"));
        let envelope: SyncEnvelope = serde_json::from_slice(&encrypted).expect("sync envelope");
        decrypt_sync_document(&envelope, "runtime-git-passphrase").expect("decrypt payload");
        let stored = runtime.list_sync_targets_blocking().expect("stored");
        assert!(
            stored[0]
                .last_result
                .as_deref()
                .is_some_and(|result| result.contains("上传完成"))
        );
    }

    #[tokio::test]
    async fn runtime_gitlab_connection_dispatch_and_errors_redact_token() {
        let server = SequenceServer::start(vec![MockResponse::new(200, b"{}".to_vec())]);
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let target = target_with_provider(
            "runtime-gitlab",
            "Runtime GitLab",
            gitlab_provider(&server.base_url()),
        );
        runtime
            .test_sync_target(&target)
            .await
            .expect("gitlab test connection");
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "GET");
        assert_eq!(
            requests[0].path,
            "/api/v4/projects/group%2Fsubgroup%2Fproject"
        );
        assert_eq!(
            requests[0].headers.get("private-token").map(String::as_str),
            Some("runtime-gitlab-secret-token")
        );

        let denied = SequenceServer::start(vec![MockResponse::new(
            500,
            b"upstream echoed runtime-gitlab-secret-token".to_vec(),
        )]);
        let target = target_with_provider(
            "runtime-gitlab-error",
            "Runtime GitLab Error",
            gitlab_provider(&denied.base_url()),
        );
        let error: RuntimeError = runtime
            .test_sync_target(&target)
            .await
            .expect_err("server error");
        let rendered = error.to_string();
        assert!(!rendered.contains("runtime-gitlab-secret-token"));
        assert!(rendered.contains("[REDACTED]"));
    }

    #[test]
    fn runtime_dispatches_gitee_push_sync_and_redacts_form_credentials() {
        let server = SequenceServer::start(vec![
            MockResponse::new(200, br#"{"id":1,"full_name":"alice/orbitdesk"}"#.to_vec()),
            MockResponse::new(404, Vec::new()),
            MockResponse::new(
                201,
                br#"{"content":{"sha":"runtime-gitee-sha-1"},"commit":{"sha":"commit-1"}}"#
                    .to_vec(),
            ),
        ]);
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let mut config = target_with_provider(
            "runtime-gitee",
            "Runtime Gitee",
            gitee_provider(&server.base_url()),
        );
        config.mode = SyncMode::PushOnly;
        config.scopes = SyncScopes {
            machines: false,
            settings: true,
            snippets: false,
            notes: false,
            proxies: false,
            forwards: false,
            known_hosts: false,
            ai: false,
            workspace: false,
            credentials: false,
        };
        let saved = runtime
            .save_sync_target_blocking(config)
            .expect("save target")
            .remove(0);
        runtime
            .test_sync_target_blocking(&saved)
            .expect("test connection");
        let result = runtime.sync_target_blocking(&saved.id).expect("gitee sync");
        assert!(!result.pulled);
        assert!(result.pushed);
        assert_eq!(result.remote_id.as_deref(), Some("runtime-gitee-sha-1"));

        let requests = server.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[0].method, "GET");
        assert_eq!(
            requests[0].path,
            "/api/v5/repos/alice/orbitdesk?access_token=runtime-gitee-secret-token"
        );
        assert_eq!(requests[1].method, "GET");
        assert_eq!(
            requests[1].path,
            "/api/v5/repos/alice/orbitdesk/contents/sync%2Fstate.json?access_token=runtime-gitee-secret-token&ref=main"
        );
        assert_eq!(requests[2].method, "POST");
        assert_eq!(
            requests[2].path,
            "/api/v5/repos/alice/orbitdesk/contents/sync%2Fstate.json"
        );
        let body: Value = serde_json::from_slice(&requests[2].body).expect("write json");
        assert_eq!(
            body["access_token"].as_str(),
            Some("runtime-gitee-secret-token")
        );
        let encrypted_text = body["content"].as_str().expect("content field");
        let encrypted = decode_base64(encrypted_text);
        let text = String::from_utf8_lossy(&encrypted);
        assert!(!text.contains("runtime-git-passphrase"));
        assert!(!text.contains("autoRefresh"));
        let envelope: SyncEnvelope = serde_json::from_slice(&encrypted).expect("sync envelope");
        decrypt_sync_document(&envelope, "runtime-git-passphrase").expect("decrypt payload");
        assert_eq!(body["branch"].as_str(), Some("main"));
        assert_eq!(body["message"].as_str(), Some("OrbitDesk encrypted sync"));
    }

    #[test]
    fn runtime_dispatches_cnb_pull_and_redacts_bearer_token() {
        let server = SequenceServer::start(vec![
            MockResponse::new(200, br#"{"name":"main","protected":false}"#.to_vec()),
            MockResponse::new(404, Vec::new()),
        ]);
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let mut target = target_with_provider(
            "runtime-cnb",
            "Runtime CNB",
            cnb_provider(&server.base_url()),
        );
        target.mode = SyncMode::PullOnly;
        runtime
            .test_sync_target_blocking(&target)
            .expect("cnb test connection");
        let saved = runtime
            .save_sync_target_blocking(target)
            .expect("save target")
            .remove(0);
        let result = runtime.sync_target_blocking(&saved.id).expect("cnb pull");
        assert!(result.pulled);
        assert!(!result.pushed);
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].path, "/team/orbitdesk/-/git/head");
        assert_eq!(
            requests[1].path,
            "/team/orbitdesk/-/git/contents/sync/state.json?ref=main"
        );
        assert_eq!(
            requests[0].headers.get("authorization").map(String::as_str),
            Some("Bearer runtime-cnb-secret-token")
        );

        let denied = SequenceServer::start(vec![MockResponse::new(
            500,
            b"upstream echoed runtime-cnb-secret-token".to_vec(),
        )]);
        let target = target_with_provider(
            "runtime-cnb-error",
            "Runtime CNB Error",
            cnb_provider(&denied.base_url()),
        );
        let error = runtime
            .test_sync_target_blocking(&target)
            .expect_err("server error");
        let rendered = error.to_string();
        assert!(!rendered.contains("runtime-cnb-secret-token"));
        assert!(rendered.contains("[REDACTED]"));
    }
}

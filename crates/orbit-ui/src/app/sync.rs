//! 云同步目标与托管加密备份工作台。

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use orbit_runtime::{
    BackupPruneReport, BackupRetentionPolicy, ManagedBackupFile, SyncConflictSummary,
    SyncConflictWinner, SyncMode, SyncProviderConfig, SyncProviderKind, SyncRunResult,
    SyncScheduleStatus, SyncScheduler, SyncSchedulerAttempt, SyncScopes, SyncTargetConfig,
};

use super::*;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const PREVIEW_BACKUP_BYTES: u64 = 8 * 1024 * 1024;
const SYNC_SCHEDULER_IDLE_POLL_MS: u64 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SyncConnectionState {
    Untested,
    Testing,
    Connected(String),
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SyncBusyKind {
    Test,
    Sync,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SyncBusy {
    pub(super) target_id: String,
    pub(super) kind: SyncBusyKind,
}

pub(super) struct SyncWorkbench {
    pub(super) preview: bool,
    pub(super) targets: Vec<SyncTargetConfig>,
    pub(super) backups: Vec<ManagedBackupFile>,
    pub(super) policy: BackupRetentionPolicy,
    pub(super) connection_states: HashMap<String, SyncConnectionState>,
    pub(super) busy: Option<SyncBusy>,
    pub(super) editor: Option<SyncTargetEditor>,
    pub(super) delete_target_confirm: Option<String>,
    pub(super) delete_backup_confirm: Option<String>,
    pub(super) expanded_conflicts: HashSet<String>,
    pub(super) scheduler: SyncScheduler,
    timer_task: Option<Task<()>>,
    pub(super) policy_count_input: Option<Entity<InputState>>,
    pub(super) policy_gib_input: Option<Entity<InputState>>,
    pub(super) policy_days_input: Option<Entity<InputState>>,
    pub(super) directory_label: String,
    pub(super) notice: Option<String>,
    pub(super) error: Option<String>,
}

impl std::fmt::Debug for SyncWorkbench {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SyncWorkbench")
            .field("preview", &self.preview)
            .field("targets", &self.targets)
            .field("backups", &self.backups)
            .field("policy", &self.policy)
            .field("connection_states", &self.connection_states)
            .field("busy", &self.busy)
            .field("expanded_conflicts", &self.expanded_conflicts.len())
            .field("scheduler", &self.scheduler)
            .finish_non_exhaustive()
    }
}

pub(super) struct SyncTargetEditor {
    pub(super) existing: Option<SyncTargetConfig>,
    pub(super) kind: SyncProviderKind,
    pub(super) mode: SyncMode,
    pub(super) enabled: bool,
    pub(super) scopes: SyncScopes,
    pub(super) allow_insecure_http: bool,
    pub(super) path_style: bool,
    pub(super) name: Entity<InputState>,
    pub(super) webdav_endpoint: Entity<InputState>,
    pub(super) webdav_username: Entity<InputState>,
    pub(super) webdav_password: Entity<InputState>,
    pub(super) gist_token: Entity<InputState>,
    pub(super) gist_id: Entity<InputState>,
    pub(super) gist_filename: Entity<InputState>,
    pub(super) gist_api_base: Entity<InputState>,
    pub(super) gitea_endpoint: Entity<InputState>,
    pub(super) gitea_token: Entity<InputState>,
    pub(super) gitea_owner: Entity<InputState>,
    pub(super) gitea_repo: Entity<InputState>,
    pub(super) gitea_file: Entity<InputState>,
    pub(super) gitea_branch: Entity<InputState>,
    pub(super) gitlab_endpoint: Entity<InputState>,
    pub(super) gitlab_token: Entity<InputState>,
    pub(super) gitlab_project: Entity<InputState>,
    pub(super) gitlab_file: Entity<InputState>,
    pub(super) gitlab_branch: Entity<InputState>,
    pub(super) gitee_endpoint: Entity<InputState>,
    pub(super) gitee_token: Entity<InputState>,
    pub(super) gitee_owner: Entity<InputState>,
    pub(super) gitee_repo: Entity<InputState>,
    pub(super) gitee_file: Entity<InputState>,
    pub(super) gitee_branch: Entity<InputState>,
    pub(super) cnb_endpoint: Entity<InputState>,
    pub(super) cnb_token: Entity<InputState>,
    pub(super) cnb_project: Entity<InputState>,
    pub(super) cnb_file: Entity<InputState>,
    pub(super) cnb_branch: Entity<InputState>,
    pub(super) s3_endpoint: Entity<InputState>,
    pub(super) s3_region: Entity<InputState>,
    pub(super) s3_bucket: Entity<InputState>,
    pub(super) s3_key: Entity<InputState>,
    pub(super) s3_access_key: Entity<InputState>,
    pub(super) s3_secret_key: Entity<InputState>,
    pub(super) timeout_secs: Entity<InputState>,
    pub(super) interval_minutes: Entity<InputState>,
    pub(super) passphrase: Entity<InputState>,
    pub(super) passphrase_confirm: Entity<InputState>,
    pub(super) error: Option<String>,
}

impl std::fmt::Debug for SyncTargetEditor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SyncTargetEditor")
            .field(
                "existing_id",
                &self.existing.as_ref().map(|target| &target.id),
            )
            .field("kind", &self.kind)
            .field("mode", &self.mode)
            .field("enabled", &self.enabled)
            .field("scopes", &self.scopes)
            .field("allow_insecure_http", &self.allow_insecure_http)
            .field("path_style", &self.path_style)
            .field(
                "interval_minutes",
                &self
                    .existing
                    .as_ref()
                    .and_then(|target| target.interval_minutes),
            )
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SyncScopeKey {
    Machines,
    Settings,
    Snippets,
    Notes,
    Proxies,
    Forwards,
    KnownHosts,
    Ai,
    Workspace,
    Credentials,
}

const SYNC_SCOPE_ITEMS: [(SyncScopeKey, &str, &str); 10] = [
    (
        SyncScopeKey::Machines,
        "主机与连接配置",
        "节点地址、分组与备注",
    ),
    (
        SyncScopeKey::Settings,
        "工作区设置",
        "自动刷新、字号与主机视图",
    ),
    (SyncScopeKey::Snippets, "快捷指令", "命令片段库"),
    (
        SyncScopeKey::Notes,
        "笔记与文件夹",
        "Markdown 正文及目录结构",
    ),
    (SyncScopeKey::Proxies, "代理配置", "跳板机与代理集合"),
    (SyncScopeKey::Forwards, "端口转发", "已保存的本地转发规则"),
    (SyncScopeKey::KnownHosts, "已知主机", "固定主机指纹"),
    (SyncScopeKey::Ai, "AI 偏好", "模型配置与知识库元数据"),
    (
        SyncScopeKey::Workspace,
        "工作区元数据",
        "删除标记与工作区附加状态",
    ),
    (
        SyncScopeKey::Credentials,
        "包含敏感凭据",
        "密码、私钥与 API 密钥",
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncFlag {
    InsecureHttp,
    PathStyle,
    Enabled,
}

impl SyncWorkbench {
    pub(super) fn empty(preview: bool) -> Self {
        Self {
            preview,
            targets: Vec::new(),
            backups: Vec::new(),
            policy: BackupRetentionPolicy::default(),
            connection_states: HashMap::new(),
            busy: None,
            editor: None,
            delete_target_confirm: None,
            delete_backup_confirm: None,
            expanded_conflicts: HashSet::new(),
            scheduler: SyncScheduler::default(),
            timer_task: None,
            policy_count_input: None,
            policy_gib_input: None,
            policy_days_input: None,
            directory_label: if preview {
                "~/OrbitDesk/backups".to_owned()
            } else {
                String::new()
            },
            notice: None,
            error: None,
        }
    }

    pub(super) fn preview() -> Self {
        let now = preview_now_ms();
        let mut workbench = Self::empty(true);
        let mut webdav_scopes = SyncScopes::safe_default();
        webdav_scopes.credentials = false;
        workbench.targets = vec![
            SyncTargetConfig {
                id: "sync-preview-webdav".to_owned(),
                name: "个人 WebDAV".to_owned(),
                provider: SyncProviderConfig::WebDav {
                    endpoint: "https://dav.example.com/orbitdesk/workspace.json".to_owned(),
                    username: Some("orbit".to_owned()),
                    password: Some("preview-webdav-password".to_owned()),
                    allow_insecure_http: false,
                    timeout_secs: 30,
                },
                passphrase: "preview-sync-passphrase".to_owned(),
                mode: SyncMode::Bidirectional,
                scopes: webdav_scopes,
                enabled: true,
                interval_minutes: Some(60),
                last_synced_at: Some(now - 2 * 3_600_000),
                last_result: Some("双向完成 · 冲突 1 · 尝试 2".to_owned()),
                last_conflicts: Some(1),
                last_conflict_details: vec![SyncConflictSummary {
                    collection: "machines".to_owned(),
                    id: "preview-node-prod-01".to_owned(),
                    winner: SyncConflictWinner::Local,
                    resolved_at_ms: now - 2 * 3_600_000,
                    kept_at_ms: now - 3 * 3_600_000,
                    rejected_at_ms: now - 4 * 3_600_000,
                }],
            },
            SyncTargetConfig {
                id: "sync-preview-gist".to_owned(),
                name: "GitHub 应急快照".to_owned(),
                provider: SyncProviderConfig::GitHubGist {
                    token: "preview-github-token".to_owned(),
                    gist_id: Some("preview-gist-id".to_owned()),
                    filename: "orbitdesk-sync.json".to_owned(),
                    api_base: "https://api.github.com".to_owned(),
                    allow_insecure_http: false,
                    timeout_secs: 30,
                },
                passphrase: "preview-gist-passphrase".to_owned(),
                mode: SyncMode::PushOnly,
                scopes: SyncScopes {
                    machines: true,
                    settings: true,
                    snippets: true,
                    notes: true,
                    proxies: false,
                    forwards: false,
                    known_hosts: false,
                    ai: false,
                    workspace: false,
                    credentials: false,
                },
                enabled: true,
                interval_minutes: None,
                last_synced_at: Some(now - 86_400_000),
                last_result: Some("上传完成 · 冲突 0 · 尝试 1".to_owned()),
                last_conflicts: Some(0),
                last_conflict_details: Vec::new(),
            },
            SyncTargetConfig {
                id: "sync-preview-s3".to_owned(),
                name: "团队 S3 归档".to_owned(),
                provider: SyncProviderConfig::S3 {
                    endpoint: "https://s3.example.com".to_owned(),
                    region: "us-east-1".to_owned(),
                    bucket: "orbitdesk-backups".to_owned(),
                    key: "sync/state.json".to_owned(),
                    access_key: "preview-access-key".to_owned(),
                    secret_key: "preview-secret-key".to_owned(),
                    path_style: true,
                    allow_insecure_http: false,
                    timeout_secs: 45,
                },
                passphrase: "preview-s3-passphrase".to_owned(),
                mode: SyncMode::PullOnly,
                scopes: SyncScopes {
                    machines: true,
                    notes: true,
                    settings: false,
                    snippets: false,
                    proxies: false,
                    forwards: false,
                    known_hosts: false,
                    ai: false,
                    workspace: false,
                    credentials: false,
                },
                enabled: true,
                interval_minutes: None,
                last_synced_at: None,
                last_result: None,
                last_conflicts: None,
                last_conflict_details: Vec::new(),
            },
            SyncTargetConfig {
                id: "sync-preview-gitea".to_owned(),
                name: "自建 Gitea 工作区".to_owned(),
                provider: SyncProviderConfig::Gitea {
                    endpoint: "https://git.example.com".to_owned(),
                    token: "preview-gitea-token".to_owned(),
                    owner: "orbit-team".to_owned(),
                    repo: "workspace-sync".to_owned(),
                    file_path: "sync/orbitdesk-sync.json".to_owned(),
                    branch: "main".to_owned(),
                    allow_insecure_http: false,
                    timeout_secs: 30,
                },
                passphrase: "preview-gitea-passphrase".to_owned(),
                mode: SyncMode::Bidirectional,
                scopes: SyncScopes {
                    machines: true,
                    settings: true,
                    snippets: true,
                    notes: true,
                    proxies: true,
                    forwards: false,
                    known_hosts: false,
                    ai: false,
                    workspace: false,
                    credentials: false,
                },
                enabled: true,
                interval_minutes: Some(120),
                last_synced_at: Some(now - 3 * 3_600_000),
                last_result: Some("双向完成 · 冲突 0 · 尝试 1".to_owned()),
                last_conflicts: Some(0),
                last_conflict_details: Vec::new(),
            },
            SyncTargetConfig {
                id: "sync-preview-gitlab".to_owned(),
                name: "团队 GitLab 快照".to_owned(),
                provider: SyncProviderConfig::GitLab {
                    endpoint: "https://gitlab.example.com".to_owned(),
                    token: "preview-gitlab-token".to_owned(),
                    project: "platform/orbitdesk".to_owned(),
                    file_path: "state/sync.json".to_owned(),
                    branch: "sync/stable".to_owned(),
                    allow_insecure_http: false,
                    timeout_secs: 45,
                },
                passphrase: "preview-gitlab-passphrase".to_owned(),
                mode: SyncMode::PushOnly,
                scopes: SyncScopes {
                    machines: true,
                    settings: true,
                    snippets: false,
                    notes: true,
                    proxies: false,
                    forwards: false,
                    known_hosts: false,
                    ai: false,
                    workspace: false,
                    credentials: false,
                },
                enabled: true,
                interval_minutes: None,
                last_synced_at: Some(now - 5 * 3_600_000),
                last_result: Some("上传完成 · 冲突 0 · 尝试 1".to_owned()),
                last_conflicts: Some(0),
                last_conflict_details: Vec::new(),
            },
            SyncTargetConfig {
                id: "sync-preview-gitee".to_owned(),
                name: "Gitee 国内镜像".to_owned(),
                provider: SyncProviderConfig::Gitee {
                    endpoint: "https://gitee.com".to_owned(),
                    token: "preview-gitee-token".to_owned(),
                    owner: "orbit-team".to_owned(),
                    repo: "workspace-sync".to_owned(),
                    file_path: "sync/orbitdesk-sync.json".to_owned(),
                    branch: "main".to_owned(),
                    allow_insecure_http: false,
                    timeout_secs: 30,
                },
                passphrase: "preview-gitee-passphrase".to_owned(),
                mode: SyncMode::Bidirectional,
                scopes: SyncScopes {
                    machines: true,
                    settings: true,
                    snippets: true,
                    notes: true,
                    proxies: false,
                    forwards: false,
                    known_hosts: false,
                    ai: false,
                    workspace: false,
                    credentials: false,
                },
                enabled: true,
                interval_minutes: None,
                last_synced_at: None,
                last_result: None,
                last_conflicts: None,
                last_conflict_details: Vec::new(),
            },
            SyncTargetConfig {
                id: "sync-preview-cnb".to_owned(),
                name: "CNB 团队同步".to_owned(),
                provider: SyncProviderConfig::Cnb {
                    endpoint: "https://cnb.cool".to_owned(),
                    token: "preview-cnb-token".to_owned(),
                    project: "platform/orbitdesk".to_owned(),
                    file_path: "sync/orbitdesk-sync.json".to_owned(),
                    branch: "main".to_owned(),
                    allow_insecure_http: false,
                    timeout_secs: 30,
                },
                passphrase: "preview-cnb-passphrase".to_owned(),
                mode: SyncMode::Bidirectional,
                scopes: SyncScopes {
                    machines: true,
                    settings: true,
                    snippets: true,
                    notes: true,
                    proxies: false,
                    forwards: false,
                    known_hosts: false,
                    ai: false,
                    workspace: false,
                    credentials: false,
                },
                enabled: true,
                interval_minutes: None,
                last_synced_at: None,
                last_result: None,
                last_conflicts: None,
                last_conflict_details: Vec::new(),
            },
        ];
        workbench
            .targets
            .sort_by_key(|target| match target.id.as_str() {
                "sync-preview-webdav" => 0,
                "sync-preview-gitea" => 1,
                "sync-preview-gitlab" => 2,
                "sync-preview-gitee" => 3,
                "sync-preview-cnb" => 4,
                "sync-preview-gist" => 5,
                "sync-preview-s3" => 6,
                _ => usize::MAX,
            });
        let preview_hash = format!(
            "{:032x}{:032x}",
            0x4f8d7c2a19b6e3d05a1c7f9024b8e6d3_u128, 0xc0a9f71245be8d6039f1a2c4e7b90d15_u128
        );
        workbench.backups = vec![
            ManagedBackupFile {
                name: format!("orbitdesk-backup-{}.orbitbackup", now - 3_600_000),
                size_bytes: 14_680_064,
                modified_ms: now - 3_600_000,
                validation: Default::default(),
            }
            .validated(preview_hash.clone(), true),
            ManagedBackupFile {
                name: format!("orbitdesk-backup-{}.orbitbackup", now - 2 * 86_400_000),
                size_bytes: 13_995_008,
                modified_ms: now - 2 * 86_400_000,
                validation: Default::default(),
            }
            .validated(preview_hash, false),
            ManagedBackupFile {
                name: format!("orbitdesk-backup-{}.orbitbackup", now - 100 * 86_400_000),
                size_bytes: 12_582_912,
                modified_ms: now - 100 * 86_400_000,
                validation: Default::default(),
            }
            .invalid("备份完整性校验失败：文件可能已被截断"),
        ];
        workbench.scheduler.replace_targets(&workbench.targets);
        workbench
    }

    pub(super) fn from_runtime(runtime: &NativeRuntime) -> Self {
        let mut workbench = Self::empty(false);
        workbench.reload_from_runtime(runtime);
        workbench
    }

    pub(super) fn reload_from_runtime(&mut self, runtime: &NativeRuntime) {
        self.reload_targets(runtime);
        self.directory_label = runtime
            .managed_backup_directory_blocking()
            .display()
            .to_string();
        match runtime.list_managed_backups_blocking() {
            Ok(backups) => self.backups = backups,
            Err(error) => {
                self.push_error(format!("读取托管备份目录失败 ({}): {error}", error.code()))
            }
        }
        match runtime.managed_backup_policy_blocking() {
            Ok(policy) => self.policy = policy,
            Err(error) => self.push_error(format!(
                "读取托管备份保留策略失败 ({}): {error}",
                error.code()
            )),
        }
        let target_ids = self
            .targets
            .iter()
            .map(|target| target.id.clone())
            .collect::<Vec<_>>();
        self.connection_states
            .retain(|id, _| target_ids.iter().any(|target_id| target_id == id));
        self.expanded_conflicts
            .retain(|id| target_ids.iter().any(|target_id| target_id == id));
        self.delete_target_confirm = self.delete_target_confirm.take().filter(|id| {
            self.targets
                .iter()
                .any(|target| target.id.as_str() == id.as_str())
        });
        self.delete_backup_confirm = self.delete_backup_confirm.take().filter(|name| {
            self.backups
                .iter()
                .any(|backup| backup.name.as_str() == name.as_str())
        });
    }

    fn reload_targets(&mut self, runtime: &NativeRuntime) {
        match runtime.list_sync_targets_blocking() {
            Ok(targets) => {
                self.targets = targets;
                self.scheduler.replace_targets(&self.targets);
            }
            Err(error) => self.push_error(format!("读取同步目标失败 ({}): {error}", error.code())),
        }
    }

    fn push_error(&mut self, message: String) {
        self.error = Some(match self.error.take() {
            Some(existing) if !existing.contains(&message) => format!("{existing} · {message}"),
            Some(existing) => existing,
            None => message,
        });
    }
}

impl Drop for SyncWorkbench {
    fn drop(&mut self) {
        self.timer_task.take();
        self.scheduler.cancel();
    }
}

impl OrbitShell {
    pub(super) fn ensure_sync_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut created = false;
        if self.sync_workbench.policy_count_input.is_none() {
            self.sync_workbench.policy_count_input =
                Some(cx.new(|cx| InputState::new(window, cx).placeholder("保留数量（1–10000）")));
            created = true;
        }
        if self.sync_workbench.policy_gib_input.is_none() {
            self.sync_workbench.policy_gib_input =
                Some(cx.new(|cx| InputState::new(window, cx).placeholder("容量上限 GiB")));
            created = true;
        }
        if self.sync_workbench.policy_days_input.is_none() {
            self.sync_workbench.policy_days_input =
                Some(cx.new(|cx| InputState::new(window, cx).placeholder("保留天数（1–3650）")));
            created = true;
        }
        if created {
            self.sync_policy_inputs(window, cx);
        }
    }

    pub(super) fn refresh_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(runtime) = self.open_runtime() {
            self.sync_workbench.error = None;
            self.sync_workbench.reload_from_runtime(&runtime);
            self.start_sync_auto_scheduler(&runtime, cx);
        }
        self.ensure_sync_inputs(window, cx);
        self.sync_policy_inputs(window, cx);
        cx.notify();
    }

    fn start_sync_auto_scheduler(&mut self, runtime: &NativeRuntime, cx: &mut Context<Self>) {
        if self.sync_workbench.preview || self.sync_workbench.timer_task.is_some() {
            return;
        }
        let scheduler = self.sync_workbench.scheduler.clone();
        if scheduler.is_stopped() {
            return;
        }
        let runtime = runtime.clone();
        let task = cx.spawn(async move |this, cx| {
            loop {
                if scheduler.is_stopped() {
                    break;
                }
                let delay_ms = scheduler
                    .next_wake_delay_ms()
                    .map(|delay| delay.clamp(250, SYNC_SCHEDULER_IDLE_POLL_MS as i64) as u64)
                    .unwrap_or(SYNC_SCHEDULER_IDLE_POLL_MS);
                cx.background_executor()
                    .timer(Duration::from_millis(delay_ms))
                    .await;
                if scheduler.is_stopped() {
                    break;
                }
                if scheduler.due_target_ids().is_empty() {
                    let alive = this.update(cx, |shell, cx| {
                        if shell.sync_workbench.timer_task.is_none()
                            || shell.sync_workbench.preview
                            || !shell.is_runtime_open()
                        {
                            return false;
                        }
                        cx.notify();
                        true
                    });
                    if !matches!(alive, Ok(true)) {
                        break;
                    }
                    continue;
                }
                let scheduler_for_task = scheduler.clone();
                let runtime_for_task = runtime.clone();
                let attempts = cx
                    .background_executor()
                    .spawn(async move {
                        scheduler_for_task.run_due_once(|target| {
                            runtime_for_task.sync_target_blocking(&target.id)
                        })
                    })
                    .await;
                if attempts.is_empty() {
                    continue;
                }
                let keep_going = this.update(cx, |shell, cx| {
                    if shell.sync_workbench.timer_task.is_none()
                        || shell.sync_workbench.preview
                        || !shell.is_runtime_open()
                    {
                        return false;
                    }
                    shell.finish_scheduled_sync(attempts, &runtime, cx);
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        });
        self.sync_workbench.timer_task = Some(task);
    }

    fn sync_policy_inputs(&self, window: &mut Window, cx: &mut App) {
        if let Some(input) = &self.sync_workbench.policy_count_input {
            input.update(cx, |state, cx| {
                state.set_value(self.sync_workbench.policy.max_count.to_string(), window, cx);
            });
        }
        if let Some(input) = &self.sync_workbench.policy_gib_input {
            input.update(cx, |state, cx| {
                state.set_value(
                    format!(
                        "{:.2}",
                        self.sync_workbench.policy.max_total_bytes as f64 / GIB
                    ),
                    window,
                    cx,
                );
            });
        }
        if let Some(input) = &self.sync_workbench.policy_days_input {
            input.update(cx, |state, cx| {
                state.set_value(
                    self.sync_workbench.policy.max_age_days.to_string(),
                    window,
                    cx,
                );
            });
        }
    }

    fn sync_policy_from_inputs(&self, cx: &App) -> Result<BackupRetentionPolicy, String> {
        let count_text = sync_input_value(self.sync_workbench.policy_count_input.as_ref(), cx);
        let gib_text = sync_input_value(self.sync_workbench.policy_gib_input.as_ref(), cx);
        let days_text = sync_input_value(self.sync_workbench.policy_days_input.as_ref(), cx);
        let max_count = count_text
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|value| (1..=10_000).contains(value))
            .ok_or_else(|| "保留数量必须在 1–10000 之间".to_owned())?;
        let gib = gib_text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && (0.001..=1024.0).contains(value))
            .ok_or_else(|| "容量上限必须在 0.001–1024 GiB 之间".to_owned())?;
        let max_age_days = days_text
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|value| (1..=3650).contains(value))
            .ok_or_else(|| "保留天数必须在 1–3650 之间".to_owned())?;
        let policy = BackupRetentionPolicy {
            max_count,
            max_total_bytes: (gib * GIB).round() as u64,
            max_age_days,
        };
        policy
            .validate()
            .map_err(|error| format!("保留策略无效: {error}"))?;
        Ok(policy)
    }

    pub(super) fn save_sync_policy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let policy = match self.sync_policy_from_inputs(cx) {
            Ok(policy) => policy,
            Err(error) => {
                self.sync_workbench.error = Some(error);
                self.sync_workbench.notice = None;
                cx.notify();
                return;
            }
        };
        if self.sync_workbench.preview {
            self.sync_workbench.policy = policy;
            self.sync_workbench.error = None;
            self.sync_workbench.notice =
                Some("预览模式：托管备份保留策略已更新（仅内存）".to_owned());
            self.model.activity = self.sync_workbench.notice.clone().unwrap_or_default();
            self.sync_policy_inputs(window, cx);
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.save_managed_backup_policy_blocking(policy) {
                Ok(saved) => {
                    self.sync_workbench.policy = saved;
                    self.sync_workbench.error = None;
                    self.sync_workbench.notice = Some("托管备份保留策略已保存".to_owned());
                    self.model.activity = self.sync_workbench.notice.clone().unwrap_or_default();
                    self.sync_policy_inputs(window, cx);
                }
                Err(error) => {
                    self.sync_workbench.error = Some(format!(
                        "保存托管备份保留策略失败 ({}): {error}",
                        error.code()
                    ));
                    self.sync_workbench.notice = None;
                    self.model.activity = self.sync_workbench.error.clone().unwrap_or_default();
                }
            }
        }
        cx.notify();
    }

    pub(super) fn prune_sync_backups(&mut self, cx: &mut Context<Self>) {
        let policy = match self.sync_policy_from_inputs(cx) {
            Ok(policy) => policy,
            Err(error) => {
                self.sync_workbench.error = Some(error);
                self.sync_workbench.notice = None;
                cx.notify();
                return;
            }
        };
        if self.sync_workbench.preview {
            let names = preview_prune_plan(&self.sync_workbench.backups, policy, preview_now_ms());
            let removed_bytes = self
                .sync_workbench
                .backups
                .iter()
                .filter(|backup| names.iter().any(|name| name == &backup.name))
                .map(|backup| backup.size_bytes)
                .sum::<u64>();
            let removed = names.len();
            self.sync_workbench
                .backups
                .retain(|backup| !names.iter().any(|name| name == &backup.name));
            self.sync_workbench.error = None;
            let message = format!(
                "预览模式：已按策略清理 {removed} 份模拟备份 · 释放 {}",
                sync_format_bytes(removed_bytes)
            );
            self.sync_workbench.notice = Some(message.clone());
            self.model.activity = message;
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.prune_managed_backups_blocking(policy) {
                Ok(report) => {
                    self.sync_workbench.error = None;
                    self.sync_workbench.reload_from_runtime(&runtime);
                    self.apply_prune_report(report);
                }
                Err(error) => {
                    self.sync_workbench.error =
                        Some(format!("执行托管备份清理失败 ({}): {error}", error.code()));
                    self.sync_workbench.notice = None;
                    self.model.activity = self.sync_workbench.error.clone().unwrap_or_default();
                }
            }
        }
        cx.notify();
    }

    fn apply_prune_report(&mut self, report: BackupPruneReport) {
        let message = format!(
            "已按保留策略清理 {} 份备份 · 释放 {}",
            report.removed.len(),
            sync_format_bytes(report.removed_bytes)
        );
        if report.failed.is_empty() {
            self.sync_workbench.error = None;
            self.sync_workbench.notice = Some(message.clone());
            self.model.activity = message;
        } else {
            self.sync_workbench.notice = Some(message);
            let error = format!("以下备份未能清理：{}", report.failed.join("、"));
            self.sync_workbench.error = Some(error.clone());
            self.model.activity = error;
        }
    }

    pub(super) fn open_sync_target_editor(
        &mut self,
        existing: Option<&SyncTargetConfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if existing.is_some_and(|target| {
            self.sync_workbench
                .scheduler
                .target_status(&target.id)
                .is_some_and(|status| status.running)
        }) {
            self.sync_workbench.error = Some("该同步目标正在执行同步，暂不能编辑".to_owned());
            self.sync_workbench.notice = None;
            cx.notify();
            return;
        }
        let name =
            cx.new(|cx| InputState::new(window, cx).placeholder("例如：个人 WebDAV / 团队 S3"));
        let webdav_endpoint = cx.new(|cx| {
            InputState::new(window, cx).placeholder("https://dav.example.com/orbitdesk.json")
        });
        let webdav_username =
            cx.new(|cx| InputState::new(window, cx).placeholder("Basic Auth 用户名（可选）"));
        let webdav_password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("WebDAV 密码")
        });
        let gist_token = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("GitHub Personal Access Token（gist 权限）")
        });
        let gist_id = cx.new(|cx| InputState::new(window, cx).placeholder("已有 Gist ID（可选）"));
        let gist_filename = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Gist 文件名，例如 orbitdesk-sync.json")
        });
        let gist_api_base =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://api.github.com"));
        let gitea_endpoint =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://gitea.example.com"));
        let gitea_token = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Gitea Token（contents 读写权限）")
        });
        let gitea_owner = cx.new(|cx| InputState::new(window, cx).placeholder("组织或用户名"));
        let gitea_repo = cx.new(|cx| InputState::new(window, cx).placeholder("仓库名"));
        let gitea_file = cx.new(|cx| {
            InputState::new(window, cx).placeholder("仓库内路径，例如 sync/orbitdesk-sync.json")
        });
        let gitea_branch = cx.new(|cx| InputState::new(window, cx).placeholder("分支，例如 main"));
        let gitlab_endpoint =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://gitlab.example.com"));
        let gitlab_token = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("GitLab Token（api 或 read/write_repository 权限）")
        });
        let gitlab_project = cx.new(|cx| {
            InputState::new(window, cx).placeholder("项目路径 group/subgroup/project 或项目 ID")
        });
        let gitlab_file = cx.new(|cx| {
            InputState::new(window, cx).placeholder("仓库内路径，例如 sync/orbitdesk-sync.json")
        });
        let gitlab_branch = cx.new(|cx| InputState::new(window, cx).placeholder("分支，例如 main"));
        let gitee_endpoint =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://gitee.com"));
        let gitee_token = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Gitee 私人令牌（projects 权限）")
        });
        let gitee_owner = cx.new(|cx| InputState::new(window, cx).placeholder("组织或用户名"));
        let gitee_repo = cx.new(|cx| InputState::new(window, cx).placeholder("仓库名"));
        let gitee_file = cx.new(|cx| {
            InputState::new(window, cx).placeholder("仓库内路径，例如 sync/orbitdesk-sync.json")
        });
        let gitee_branch = cx.new(|cx| InputState::new(window, cx).placeholder("分支，例如 main"));
        let cnb_endpoint = cx.new(|cx| InputState::new(window, cx).placeholder("https://cnb.cool"));
        let cnb_token = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("CNB 访问令牌（repo-code:rw 与仓库元数据读取权限）")
        });
        let cnb_project =
            cx.new(|cx| InputState::new(window, cx).placeholder("仓库路径 group/repository"));
        let cnb_file = cx.new(|cx| {
            InputState::new(window, cx).placeholder("仓库内路径，例如 sync/orbitdesk-sync.json")
        });
        let cnb_branch = cx.new(|cx| InputState::new(window, cx).placeholder("分支，例如 main"));
        let s3_endpoint =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://s3.example.com"));
        let s3_region = cx.new(|cx| InputState::new(window, cx).placeholder("us-east-1"));
        let s3_bucket = cx.new(|cx| InputState::new(window, cx).placeholder("bucket 名称"));
        let s3_key =
            cx.new(|cx| InputState::new(window, cx).placeholder("对象键，例如 sync/state.json"));
        let s3_access_key = cx.new(|cx| InputState::new(window, cx).placeholder("S3 Access Key"));
        let s3_secret_key = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("S3 Secret Key")
        });
        let timeout_secs =
            cx.new(|cx| InputState::new(window, cx).placeholder("连接超时（1–300 秒）"));
        let interval_minutes = cx.new(|cx| {
            InputState::new(window, cx).placeholder("自动同步周期（留空或 0 为手动，5–10080 分钟）")
        });
        let passphrase = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("同步口令（8–128 个字符）")
        });
        let passphrase_confirm = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("再次输入同步口令")
        });

        set_sync_input(
            &name,
            existing.map(|target| target.name.clone()),
            window,
            cx,
        );
        timeout_secs.update(cx, |state, cx| state.set_value("30", window, cx));
        gist_filename.update(cx, |state, cx| {
            state.set_value("orbitdesk-sync.json", window, cx);
        });
        gist_api_base.update(cx, |state, cx| {
            state.set_value("https://api.github.com", window, cx);
        });
        gitea_file.update(cx, |state, cx| {
            state.set_value("sync/orbitdesk-sync.json", window, cx);
        });
        gitea_branch.update(cx, |state, cx| {
            state.set_value("main", window, cx);
        });
        gitlab_file.update(cx, |state, cx| {
            state.set_value("sync/orbitdesk-sync.json", window, cx);
        });
        gitlab_branch.update(cx, |state, cx| {
            state.set_value("main", window, cx);
        });
        gitee_file.update(cx, |state, cx| {
            state.set_value("sync/orbitdesk-sync.json", window, cx);
        });
        gitee_branch.update(cx, |state, cx| {
            state.set_value("main", window, cx);
        });
        cnb_file.update(cx, |state, cx| {
            state.set_value("sync/orbitdesk-sync.json", window, cx);
        });
        cnb_branch.update(cx, |state, cx| {
            state.set_value("main", window, cx);
        });
        let mut kind = SyncProviderKind::WebDav;
        let mut mode = SyncMode::Bidirectional;
        let mut enabled = true;
        let mut scopes = SyncScopes::safe_default();
        let mut allow_insecure_http = false;
        let mut path_style = false;
        if let Some(target) = existing {
            kind = target.provider_kind();
            mode = target.mode;
            enabled = target.enabled;
            scopes = target.scopes.clone();
            set_sync_input(
                &interval_minutes,
                target.interval_minutes.map(|minutes| minutes.to_string()),
                window,
                cx,
            );
            match &target.provider {
                SyncProviderConfig::WebDav {
                    endpoint,
                    username,
                    allow_insecure_http: insecure,
                    timeout_secs: timeout,
                    ..
                } => {
                    set_sync_input(&webdav_endpoint, Some(endpoint.clone()), window, cx);
                    set_sync_input(&webdav_username, username.clone(), window, cx);
                    allow_insecure_http = *insecure;
                    set_sync_input(&timeout_secs, Some(timeout.to_string()), window, cx);
                    webdav_password.update(cx, |state, cx| {
                        state.set_placeholder("留空保留当前 WebDAV 密码", window, cx);
                    });
                }
                SyncProviderConfig::GitHubGist {
                    gist_id: existing_gist_id,
                    filename,
                    api_base,
                    allow_insecure_http: insecure,
                    timeout_secs: timeout,
                    ..
                } => {
                    set_sync_input(&gist_id, existing_gist_id.clone(), window, cx);
                    set_sync_input(&gist_filename, Some(filename.clone()), window, cx);
                    set_sync_input(&gist_api_base, Some(api_base.clone()), window, cx);
                    allow_insecure_http = *insecure;
                    set_sync_input(&timeout_secs, Some(timeout.to_string()), window, cx);
                    gist_token.update(cx, |state, cx| {
                        state.set_placeholder("留空保留当前 GitHub Token", window, cx);
                    });
                }
                SyncProviderConfig::Gitea {
                    endpoint,
                    owner,
                    repo,
                    file_path,
                    branch,
                    allow_insecure_http: insecure,
                    timeout_secs: timeout,
                    ..
                } => {
                    set_sync_input(&gitea_endpoint, Some(endpoint.clone()), window, cx);
                    set_sync_input(&gitea_owner, Some(owner.clone()), window, cx);
                    set_sync_input(&gitea_repo, Some(repo.clone()), window, cx);
                    set_sync_input(&gitea_file, Some(file_path.clone()), window, cx);
                    set_sync_input(&gitea_branch, Some(branch.clone()), window, cx);
                    allow_insecure_http = *insecure;
                    set_sync_input(&timeout_secs, Some(timeout.to_string()), window, cx);
                    gitea_token.update(cx, |state, cx| {
                        state.set_placeholder("留空保留当前 Gitea Token", window, cx);
                    });
                }
                SyncProviderConfig::GitLab {
                    endpoint,
                    project,
                    file_path,
                    branch,
                    allow_insecure_http: insecure,
                    timeout_secs: timeout,
                    ..
                } => {
                    set_sync_input(&gitlab_endpoint, Some(endpoint.clone()), window, cx);
                    set_sync_input(&gitlab_project, Some(project.clone()), window, cx);
                    set_sync_input(&gitlab_file, Some(file_path.clone()), window, cx);
                    set_sync_input(&gitlab_branch, Some(branch.clone()), window, cx);
                    allow_insecure_http = *insecure;
                    set_sync_input(&timeout_secs, Some(timeout.to_string()), window, cx);
                    gitlab_token.update(cx, |state, cx| {
                        state.set_placeholder("留空保留当前 GitLab Token", window, cx);
                    });
                }
                SyncProviderConfig::Gitee {
                    endpoint,
                    owner,
                    repo,
                    file_path,
                    branch,
                    allow_insecure_http: insecure,
                    timeout_secs: timeout,
                    ..
                } => {
                    set_sync_input(&gitee_endpoint, Some(endpoint.clone()), window, cx);
                    set_sync_input(&gitee_owner, Some(owner.clone()), window, cx);
                    set_sync_input(&gitee_repo, Some(repo.clone()), window, cx);
                    set_sync_input(&gitee_file, Some(file_path.clone()), window, cx);
                    set_sync_input(&gitee_branch, Some(branch.clone()), window, cx);
                    allow_insecure_http = *insecure;
                    set_sync_input(&timeout_secs, Some(timeout.to_string()), window, cx);
                    gitee_token.update(cx, |state, cx| {
                        state.set_placeholder("留空保留当前 Gitee Token", window, cx);
                    });
                }
                SyncProviderConfig::Cnb {
                    endpoint,
                    project,
                    file_path,
                    branch,
                    allow_insecure_http: insecure,
                    timeout_secs: timeout,
                    ..
                } => {
                    set_sync_input(&cnb_endpoint, Some(endpoint.clone()), window, cx);
                    set_sync_input(&cnb_project, Some(project.clone()), window, cx);
                    set_sync_input(&cnb_file, Some(file_path.clone()), window, cx);
                    set_sync_input(&cnb_branch, Some(branch.clone()), window, cx);
                    allow_insecure_http = *insecure;
                    set_sync_input(&timeout_secs, Some(timeout.to_string()), window, cx);
                    cnb_token.update(cx, |state, cx| {
                        state.set_placeholder("留空保留当前 CNB Token", window, cx);
                    });
                }
                SyncProviderConfig::S3 {
                    endpoint,
                    region,
                    bucket,
                    key,
                    path_style: style,
                    allow_insecure_http: insecure,
                    timeout_secs: timeout,
                    ..
                } => {
                    set_sync_input(&s3_endpoint, Some(endpoint.clone()), window, cx);
                    set_sync_input(&s3_region, Some(region.clone()), window, cx);
                    set_sync_input(&s3_bucket, Some(bucket.clone()), window, cx);
                    set_sync_input(&s3_key, Some(key.clone()), window, cx);
                    path_style = *style;
                    allow_insecure_http = *insecure;
                    set_sync_input(&timeout_secs, Some(timeout.to_string()), window, cx);
                    s3_access_key.update(cx, |state, cx| {
                        state.set_placeholder("留空保留当前 Access Key", window, cx);
                    });
                    s3_secret_key.update(cx, |state, cx| {
                        state.set_placeholder("留空保留当前 Secret Key", window, cx);
                    });
                }
            }
            passphrase.update(cx, |state, cx| {
                state.set_placeholder("留空保留当前同步口令", window, cx);
            });
            passphrase_confirm.update(cx, |state, cx| {
                state.set_placeholder("留空保留当前同步口令", window, cx);
            });
        }
        name.update(cx, |state, cx| state.focus(window, cx));
        self.command_palette = None;
        self.node_editor = None;
        self.delete_confirm = None;
        self.forward_dialog = None;
        self.sync_workbench.delete_target_confirm = None;
        self.sync_workbench.error = None;
        self.sync_workbench.editor = Some(SyncTargetEditor {
            existing: existing.cloned(),
            kind,
            mode,
            enabled,
            scopes,
            allow_insecure_http,
            path_style,
            name,
            webdav_endpoint,
            webdav_username,
            webdav_password,
            gist_token,
            gist_id,
            gist_filename,
            gist_api_base,
            gitea_endpoint,
            gitea_token,
            gitea_owner,
            gitea_repo,
            gitea_file,
            gitea_branch,
            gitlab_endpoint,
            gitlab_token,
            gitlab_project,
            gitlab_file,
            gitlab_branch,
            gitee_endpoint,
            gitee_token,
            gitee_owner,
            gitee_repo,
            gitee_file,
            gitee_branch,
            cnb_endpoint,
            cnb_token,
            cnb_project,
            cnb_file,
            cnb_branch,
            s3_endpoint,
            s3_region,
            s3_bucket,
            s3_key,
            s3_access_key,
            s3_secret_key,
            timeout_secs,
            interval_minutes,
            passphrase,
            passphrase_confirm,
            error: None,
        });
        cx.notify();
    }

    pub(super) fn close_sync_target_editor(&mut self, cx: &mut Context<Self>) {
        self.sync_workbench.editor = None;
        cx.notify();
    }

    fn sync_editor_error(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some(editor) = self.sync_workbench.editor.as_mut() {
            editor.error = Some(error);
        }
        cx.notify();
    }

    pub(super) fn submit_sync_target_editor(&mut self, cx: &mut Context<Self>) {
        let target_running = self
            .sync_workbench
            .editor
            .as_ref()
            .and_then(|editor| editor.existing.as_ref())
            .is_some_and(|target| {
                self.sync_workbench
                    .scheduler
                    .target_status(&target.id)
                    .is_some_and(|status| status.running)
            });
        if target_running {
            self.sync_editor_error("该同步目标正在执行同步，暂不能保存配置".to_owned(), cx);
            return;
        }
        let Some(editor) = self.sync_workbench.editor.as_ref() else {
            return;
        };
        let config = match sync_target_from_editor(editor, cx) {
            Ok(config) => config,
            Err(error) => {
                self.sync_editor_error(error, cx);
                return;
            }
        };
        let is_edit = editor.existing.is_some();
        let changed_identity = editor.existing.as_ref().is_some_and(|existing| {
            existing.provider != config.provider || existing.passphrase != config.passphrase
        });
        let message = if is_edit {
            format!("已保存同步目标 {}", config.name)
        } else {
            format!("已创建同步目标 {}", config.name)
        };
        if self.sync_workbench.preview {
            let mut saved = config.clone();
            if saved.id.trim().is_empty() {
                saved.id = unique_preview_target_id(&self.sync_workbench.targets);
            }
            if let Some(existing) = self
                .sync_workbench
                .targets
                .iter_mut()
                .find(|target| target.id == saved.id)
            {
                *existing = saved.clone();
            } else {
                self.sync_workbench.targets.push(saved.clone());
                self.sync_workbench
                    .connection_states
                    .entry(saved.id.clone())
                    .or_insert(SyncConnectionState::Untested);
            }
            if changed_identity {
                self.sync_workbench
                    .connection_states
                    .insert(saved.id.clone(), SyncConnectionState::Untested);
            }
            self.sync_workbench.editor = None;
            self.sync_workbench.error = None;
            let notice = format!("预览模式：{message}（仅内存）");
            self.sync_workbench.notice = Some(notice.clone());
            self.model.activity = notice;
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.save_sync_target_blocking(config) {
                Ok(targets) => {
                    self.sync_workbench.targets = targets;
                    if changed_identity {
                        self.sync_workbench.connection_states.insert(
                            self.sync_workbench
                                .editor
                                .as_ref()
                                .and_then(|editor| editor.existing.as_ref())
                                .map(|target| target.id.clone())
                                .unwrap_or_default(),
                            SyncConnectionState::Untested,
                        );
                    }
                    self.sync_workbench.editor = None;
                    self.sync_workbench.error = None;
                    self.sync_workbench.notice = Some(message.clone());
                    self.model.activity = message;
                }
                Err(error) => {
                    self.sync_editor_error(
                        format!("保存同步目标失败 ({}): {error}", error.code()),
                        cx,
                    );
                    return;
                }
            }
        } else {
            self.sync_editor_error(
                "当前工作区不可写；请先解锁真实工作区后再保存同步目标。".to_owned(),
                cx,
            );
            return;
        }
        self.sync_workbench
            .scheduler
            .replace_targets(&self.sync_workbench.targets);
        cx.notify();
    }

    fn toggle_sync_editor_flag(&mut self, flag: SyncFlag, cx: &mut Context<Self>) {
        if let Some(editor) = self.sync_workbench.editor.as_mut() {
            match flag {
                SyncFlag::InsecureHttp => {
                    editor.allow_insecure_http = !editor.allow_insecure_http;
                }
                SyncFlag::PathStyle => editor.path_style = !editor.path_style,
                SyncFlag::Enabled => editor.enabled = !editor.enabled,
            }
            editor.error = None;
        }
        cx.notify();
    }

    pub(super) fn set_sync_editor_kind(&mut self, kind: SyncProviderKind, cx: &mut Context<Self>) {
        if let Some(editor) = self.sync_workbench.editor.as_mut() {
            editor.kind = kind;
            editor.error = None;
        }
        cx.notify();
    }

    pub(super) fn set_sync_editor_mode(&mut self, mode: SyncMode, cx: &mut Context<Self>) {
        if let Some(editor) = self.sync_workbench.editor.as_mut() {
            editor.mode = mode;
            editor.error = None;
        }
        cx.notify();
    }

    pub(super) fn toggle_sync_editor_scope(&mut self, key: SyncScopeKey, cx: &mut Context<Self>) {
        if let Some(editor) = self.sync_workbench.editor.as_mut() {
            let next = !sync_scope_value(&editor.scopes, key);
            set_sync_scope(&mut editor.scopes, key, next);
            editor.error = None;
        }
        cx.notify();
    }

    pub(super) fn reset_sync_editor_scopes(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.sync_workbench.editor.as_mut() {
            editor.scopes = SyncScopes::safe_default();
            editor.error = None;
        }
        cx.notify();
    }

    pub(super) fn request_delete_sync_target(&mut self, target_id: String, cx: &mut Context<Self>) {
        self.sync_workbench.delete_target_confirm = Some(target_id);
        cx.notify();
    }

    pub(super) fn cancel_delete_sync_target(&mut self, cx: &mut Context<Self>) {
        self.sync_workbench.delete_target_confirm = None;
        cx.notify();
    }

    pub(super) fn confirm_delete_sync_target(&mut self, target_id: String, cx: &mut Context<Self>) {
        if self
            .sync_workbench
            .busy
            .as_ref()
            .is_some_and(|busy| busy.target_id == target_id)
            || self
                .sync_workbench
                .scheduler
                .target_status(&target_id)
                .is_some_and(|status| status.running)
        {
            return;
        }
        let Some(name) = self
            .sync_workbench
            .targets
            .iter()
            .find(|target| target.id == target_id)
            .map(|target| target.name.clone())
        else {
            self.sync_workbench.delete_target_confirm = None;
            cx.notify();
            return;
        };
        if self.sync_workbench.preview {
            self.sync_workbench
                .targets
                .retain(|target| target.id != target_id);
            self.sync_workbench.connection_states.remove(&target_id);
            self.sync_workbench.expanded_conflicts.remove(&target_id);
            self.sync_workbench
                .scheduler
                .replace_targets(&self.sync_workbench.targets);
            self.sync_workbench.delete_target_confirm = None;
            self.sync_workbench.error = None;
            let notice = format!("预览模式：已删除同步目标 {name}");
            self.sync_workbench.notice = Some(notice.clone());
            self.model.activity = notice;
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.delete_sync_target_blocking(&target_id) {
                Ok(targets) => {
                    self.sync_workbench.scheduler.remove_target(&target_id);
                    self.sync_workbench.targets = targets;
                    self.sync_workbench.connection_states.remove(&target_id);
                    self.sync_workbench.expanded_conflicts.remove(&target_id);
                    self.sync_workbench.delete_target_confirm = None;
                    self.sync_workbench.error = None;
                    let notice = format!("已删除同步目标 {name}");
                    self.sync_workbench.notice = Some(notice.clone());
                    self.model.activity = notice;
                }
                Err(error) => {
                    self.sync_workbench.error =
                        Some(format!("删除同步目标失败 ({}): {error}", error.code()));
                    self.sync_workbench.notice = None;
                    self.sync_workbench.delete_target_confirm = None;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_sync_target_enabled(&mut self, target_id: String, cx: &mut Context<Self>) {
        if self.sync_workbench.busy.is_some()
            || self
                .sync_workbench
                .scheduler
                .target_status(&target_id)
                .is_some_and(|status| status.running)
        {
            return;
        }
        let Some(mut config) = self
            .sync_workbench
            .targets
            .iter()
            .find(|target| target.id == target_id)
            .cloned()
        else {
            return;
        };
        config.enabled = !config.enabled;
        let label = if config.enabled {
            "已启用"
        } else {
            "已暂停"
        };
        if self.sync_workbench.preview {
            if let Some(saved) = self
                .sync_workbench
                .targets
                .iter_mut()
                .find(|target| target.id == target_id)
            {
                saved.enabled = config.enabled;
            }
            self.sync_workbench.error = None;
            let notice = format!("{} {label}", config.name);
            self.sync_workbench.notice = Some(notice.clone());
            self.model.activity = notice;
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.save_sync_target_blocking(config) {
                Ok(targets) => {
                    self.sync_workbench.targets = targets;
                    self.sync_workbench.error = None;
                    let notice = format!(
                        "{} {label}",
                        self.sync_workbench
                            .targets
                            .iter()
                            .find(|target| target.id == target_id)
                            .map(|target| target.name.as_str())
                            .unwrap_or("同步目标")
                    );
                    self.sync_workbench.notice = Some(notice.clone());
                    self.model.activity = notice;
                }
                Err(error) => {
                    self.sync_workbench.error =
                        Some(format!("更新同步目标状态失败 ({}): {error}", error.code()));
                    self.sync_workbench.notice = None;
                }
            }
        }
        self.sync_workbench
            .scheduler
            .replace_targets(&self.sync_workbench.targets);
        cx.notify();
    }

    pub(super) fn test_sync_target(&mut self, target_id: String, cx: &mut Context<Self>) {
        if self.sync_workbench.busy.is_some() {
            return;
        }
        let Some(target) = self
            .sync_workbench
            .targets
            .iter()
            .find(|target| target.id == target_id)
            .cloned()
        else {
            return;
        };
        if self.sync_workbench.preview {
            self.finish_sync_connection_test(target_id, Ok(()), true, cx);
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.sync_workbench.error = Some("只有已解锁的本地工作区可以测试远端连接".to_owned());
            cx.notify();
            return;
        };
        self.sync_workbench.busy = Some(SyncBusy {
            target_id: target_id.clone(),
            kind: SyncBusyKind::Test,
        });
        self.sync_workbench
            .connection_states
            .insert(target_id.clone(), SyncConnectionState::Testing);
        self.sync_workbench.error = None;
        self.sync_workbench.notice = None;
        self.model.activity = format!("正在测试 {} 的连接…", target.name);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.test_sync_target_blocking(&target) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.finish_sync_connection_test(target_id, result, false, cx);
            });
        })
        .detach();
    }

    fn finish_sync_connection_test(
        &mut self,
        target_id: String,
        result: Result<(), RuntimeError>,
        preview: bool,
        cx: &mut Context<Self>,
    ) {
        if !preview
            && !self
                .sync_workbench
                .busy
                .as_ref()
                .is_some_and(|busy| busy.target_id == target_id && busy.kind == SyncBusyKind::Test)
        {
            return;
        }
        let name = self
            .sync_workbench
            .targets
            .iter()
            .find(|target| target.id == target_id)
            .map(|target| target.name.clone())
            .unwrap_or_else(|| "同步目标".to_owned());
        match result {
            Ok(()) => {
                let detail = if preview {
                    "连接正常 · 预览模拟"
                } else {
                    "连接正常 · 远端已响应"
                };
                self.sync_workbench
                    .connection_states
                    .insert(target_id, SyncConnectionState::Connected(detail.to_owned()));
                self.sync_workbench.busy = None;
                self.sync_workbench.error = None;
                let notice = format!("{name} · {detail}");
                self.sync_workbench.notice = Some(notice.clone());
                self.model.activity = notice;
            }
            Err(error) => {
                let message = format!("连接失败 ({}): {error}", error.code());
                self.sync_workbench
                    .connection_states
                    .insert(target_id, SyncConnectionState::Failed(message.clone()));
                self.sync_workbench.busy = None;
                self.sync_workbench.notice = None;
                let error_message = format!("{name} · {message}");
                self.sync_workbench.error = Some(error_message.clone());
                self.model.activity = error_message;
            }
        }
        cx.notify();
    }

    pub(super) fn run_sync_target(&mut self, target_id: String, cx: &mut Context<Self>) {
        if self.sync_workbench.busy.is_some() {
            return;
        }
        let Some(target) = self
            .sync_workbench
            .targets
            .iter()
            .find(|target| target.id == target_id)
            .cloned()
        else {
            return;
        };
        if !target.enabled {
            self.sync_workbench.error = Some("该同步目标已暂停，请先启用后再立即同步".to_owned());
            self.sync_workbench.notice = None;
            cx.notify();
            return;
        }
        if self
            .sync_workbench
            .scheduler
            .target_status(&target_id)
            .is_some_and(|status| status.running)
        {
            self.sync_workbench.error = Some("该同步目标正在执行同步，请稍后重试".to_owned());
            self.sync_workbench.notice = None;
            cx.notify();
            return;
        }
        if self.sync_workbench.preview {
            self.finish_preview_sync(target_id, cx);
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.sync_workbench.error = Some("只有已解锁的本地工作区可以执行云同步".to_owned());
            cx.notify();
            return;
        };
        self.sync_workbench.busy = Some(SyncBusy {
            target_id: target_id.clone(),
            kind: SyncBusyKind::Sync,
        });
        self.sync_workbench
            .connection_states
            .insert(target_id.clone(), SyncConnectionState::Testing);
        self.sync_workbench.error = None;
        self.sync_workbench.notice = None;
        self.model.activity = format!("正在同步 {}…", target.name);
        cx.notify();
        let runtime_for_task = runtime.clone();
        let scheduler_for_task = self.sync_workbench.scheduler.clone();
        let task_id = target_id.clone();
        let task = cx.background_executor().spawn(async move {
            match scheduler_for_task.run_target_now(&task_id, |_| {
                runtime_for_task.sync_target_blocking(&task_id)
            }) {
                Ok(result) => result,
                Err(error) => Err(RuntimeError::InvalidArgument(error.to_string())),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.finish_real_sync(target_id, result, &runtime, cx);
            });
        })
        .detach();
    }

    fn finish_preview_sync(&mut self, target_id: String, cx: &mut Context<Self>) {
        let Some(target) = self
            .sync_workbench
            .targets
            .iter_mut()
            .find(|target| target.id == target_id)
        else {
            return;
        };
        let now = preview_now_ms();
        let conflicts = if target.mode == SyncMode::Bidirectional {
            target.last_conflicts.unwrap_or(0)
        } else {
            0
        };
        let action = match target.mode {
            SyncMode::Bidirectional => "双向完成",
            SyncMode::PullOnly => "拉取完成",
            SyncMode::PushOnly => "上传完成",
        };
        target.last_synced_at = Some(now);
        target.last_conflicts = Some(conflicts);
        target.last_result = Some(format!("{action} · 冲突 {conflicts} · 尝试 1"));
        if conflicts == 0 {
            target.last_conflict_details.clear();
        } else if target.last_conflict_details.len() != conflicts as usize {
            target.last_conflict_details = (0..conflicts as usize)
                .map(|index| SyncConflictSummary {
                    collection: "machines".to_owned(),
                    id: format!("preview-record-{}", index + 1),
                    winner: if index.is_multiple_of(2) {
                        SyncConflictWinner::Local
                    } else {
                        SyncConflictWinner::Remote
                    },
                    resolved_at_ms: now,
                    kept_at_ms: now.saturating_sub((index as i64 + 1) * 60_000),
                    rejected_at_ms: now.saturating_sub((index as i64 + 2) * 60_000),
                })
                .collect();
        }
        let name = target.name.clone();
        let mode = target.mode;
        self.sync_workbench.connection_states.insert(
            target_id,
            SyncConnectionState::Connected("连接正常 · 预览模拟".to_owned()),
        );
        self.sync_workbench.error = None;
        let notice = format!(
            "预览模式：{name} 已模拟{} · 冲突 {} · 未访问远端",
            mode.label(),
            conflicts
        );
        self.sync_workbench.notice = Some(notice.clone());
        self.model.activity = notice;
        cx.notify();
    }

    fn finish_real_sync(
        &mut self,
        target_id: String,
        result: Result<SyncRunResult, RuntimeError>,
        runtime: &NativeRuntime,
        cx: &mut Context<Self>,
    ) {
        if !self
            .sync_workbench
            .busy
            .as_ref()
            .is_some_and(|busy| busy.target_id == target_id && busy.kind == SyncBusyKind::Sync)
        {
            return;
        }
        self.sync_workbench.busy = None;
        match result {
            Ok(run) => {
                self.sync_workbench.error = None;
                self.sync_workbench.reload_targets(runtime);
                self.sync_workbench.connection_states.insert(
                    target_id,
                    SyncConnectionState::Connected("连接正常 · 最近同步完成".to_owned()),
                );
                let message = format!(
                    "{} · 冲突 {} · 尝试 {} · 应用 主机 {} / 笔记 {} / 文件夹 {}",
                    match run.mode {
                        SyncMode::Bidirectional => "双向同步完成",
                        SyncMode::PullOnly => "拉取完成",
                        SyncMode::PushOnly => "上传完成",
                    },
                    run.conflicts.len(),
                    run.attempts,
                    run.applied.machines,
                    run.applied.notes,
                    run.applied.note_folders,
                );
                self.sync_workbench.notice = Some(message.clone());
                self.model.activity = message;
            }
            Err(error) => {
                let message = format!("同步失败 ({}): {error}", error.code());
                self.sync_workbench
                    .connection_states
                    .insert(target_id, SyncConnectionState::Failed(message.clone()));
                self.sync_workbench.error = Some(message.clone());
                self.sync_workbench.notice = None;
                self.model.activity = message;
            }
        }
        cx.notify();
    }

    fn finish_scheduled_sync(
        &mut self,
        attempts: Vec<SyncSchedulerAttempt>,
        runtime: &NativeRuntime,
        cx: &mut Context<Self>,
    ) {
        let mut succeeded = 0_usize;
        let mut conflicts = 0_usize;
        let mut failures = Vec::new();
        let mut states = Vec::with_capacity(attempts.len());
        for attempt in attempts {
            match attempt.result {
                Ok(run) => {
                    succeeded += 1;
                    conflicts = conflicts.saturating_add(run.conflicts.len());
                    states.push((
                        attempt.target_id.clone(),
                        SyncConnectionState::Connected(format!(
                            "连接正常 · 周期同步完成 · 尝试 {}",
                            run.attempts
                        )),
                    ));
                }
                Err(error_code) => {
                    failures.push((attempt.target_id.clone(), error_code));
                    states.push((
                        attempt.target_id,
                        SyncConnectionState::Failed("周期同步失败，已按策略退避重试".to_owned()),
                    ));
                }
            }
        }
        self.sync_workbench.reload_targets(runtime);
        let target_ids = self
            .sync_workbench
            .targets
            .iter()
            .map(|target| target.id.clone())
            .collect::<HashSet<_>>();
        for (target_id, state) in states {
            if target_ids.contains(&target_id) {
                self.sync_workbench
                    .connection_states
                    .insert(target_id, state);
            }
        }
        if succeeded > 0 {
            let message = format!("周期同步完成 · {succeeded} 个目标 · 冲突 {conflicts}");
            self.sync_workbench.notice = Some(message.clone());
            if failures.is_empty() {
                self.sync_workbench.error = None;
                self.model.activity = message;
            }
        }
        if !failures.is_empty() {
            if succeeded == 0 {
                self.sync_workbench.notice = None;
            }
            let details = failures
                .iter()
                .map(|(target_id, code)| {
                    let name = self
                        .sync_workbench
                        .targets
                        .iter()
                        .find(|target| target.id == *target_id)
                        .map(|target| target.name.as_str())
                        .unwrap_or("同步目标");
                    format!("{name} ({code})")
                })
                .collect::<Vec<_>>()
                .join("、");
            let message = format!("周期同步有 {} 个目标失败：{details}", failures.len());
            self.sync_workbench.error = Some(message.clone());
            self.model.activity = message;
        }
        cx.notify();
    }

    pub(super) fn request_delete_managed_backup(&mut self, name: String, cx: &mut Context<Self>) {
        self.sync_workbench.delete_backup_confirm = Some(name);
        cx.notify();
    }

    pub(super) fn cancel_delete_managed_backup(&mut self, cx: &mut Context<Self>) {
        self.sync_workbench.delete_backup_confirm = None;
        cx.notify();
    }

    pub(super) fn confirm_delete_managed_backup(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.sync_workbench.delete_backup_confirm.clone() else {
            return;
        };
        if self.sync_workbench.preview {
            let before = self.sync_workbench.backups.len();
            self.sync_workbench
                .backups
                .retain(|backup| backup.name != name);
            let deleted = self.sync_workbench.backups.len() != before;
            self.sync_workbench.delete_backup_confirm = None;
            self.sync_workbench.error = None;
            let notice = if deleted {
                format!("预览模式：已删除托管备份 {name}（仅内存）")
            } else {
                format!("预览模式：托管备份 {name} 已不存在")
            };
            self.sync_workbench.notice = Some(notice.clone());
            self.model.activity = notice;
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.delete_managed_backup_blocking(&name) {
                Ok(deleted) => {
                    self.sync_workbench.delete_backup_confirm = None;
                    self.sync_workbench.error = None;
                    self.sync_workbench.reload_from_runtime(&runtime);
                    let notice = if deleted {
                        format!("已删除托管备份 {name}")
                    } else {
                        format!("托管备份 {name} 已不存在")
                    };
                    self.sync_workbench.notice = Some(notice.clone());
                    self.model.activity = notice;
                }
                Err(error) => {
                    self.sync_workbench.delete_backup_confirm = None;
                    self.sync_workbench.error =
                        Some(format!("删除托管备份失败 ({}): {error}", error.code()));
                    self.sync_workbench.notice = None;
                    self.model.activity = self.sync_workbench.error.clone().unwrap_or_default();
                }
            }
        }
        cx.notify();
    }

    pub(super) fn preview_create_managed_backup(&mut self) -> ManagedBackupFile {
        let now = preview_now_ms();
        let base = format!("orbitdesk-backup-{now}.orbitbackup");
        let mut name = base.clone();
        let stem = base.trim_end_matches(".orbitbackup");
        let mut suffix = 1_u32;
        while self
            .sync_workbench
            .backups
            .iter()
            .any(|backup| backup.name == name)
        {
            name = format!("{stem}-{suffix}.orbitbackup");
            suffix = suffix.saturating_add(1);
        }
        let backup = ManagedBackupFile {
            name: name.clone(),
            size_bytes: PREVIEW_BACKUP_BYTES,
            modified_ms: now,
            validation: Default::default(),
        }
        .validated(
            format!(
                "{:032x}{:032x}",
                0x7e91a4c2d8f63b50c14e9a7d2f80b635_u128, 0x0a6c3e1f84bd9275d012f3a8c6e94b27_u128
            ),
            true,
        );
        self.sync_workbench.backups.insert(0, backup.clone());
        self.sync_workbench.error = None;
        let notice = format!(
            "预览模式：已创建托管加密备份 {name} · {}",
            sync_format_bytes(backup.size_bytes)
        );
        self.sync_workbench.notice = Some(notice.clone());
        self.model.activity = notice;
        backup
    }

    pub(super) fn preview_restore_managed_backup(&mut self, name: &str) -> bool {
        if !self
            .sync_workbench
            .backups
            .iter()
            .any(|backup| backup.name == name)
        {
            self.sync_workbench.error = Some(format!("托管备份 {name} 不存在"));
            return false;
        }
        self.sync_workbench.error = None;
        let notice = format!("预览模式：已模拟恢复托管备份 {name}（未替换工作区）");
        self.sync_workbench.notice = Some(notice.clone());
        self.model.activity = notice;
        true
    }

    pub(super) fn toggle_sync_conflicts(&mut self, target_id: String, cx: &mut Context<Self>) {
        if !self.sync_workbench.expanded_conflicts.remove(&target_id) {
            self.sync_workbench.expanded_conflicts.insert(target_id);
        }
        cx.notify();
    }

    pub(super) fn verify_managed_backup(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(backup) = self
            .sync_workbench
            .backups
            .iter()
            .find(|backup| backup.name == name)
            .cloned()
        else {
            self.sync_workbench.error = Some(format!("托管备份 {name} 不存在"));
            self.sync_workbench.notice = None;
            cx.notify();
            return;
        };
        if self.sync_workbench.preview {
            if let Some(reason) = backup.validation.failure_reason() {
                let message = format!("预览模式：{name} 校验失败 · {reason}（未读取磁盘）");
                self.sync_workbench.error = Some(message.clone());
                self.sync_workbench.notice = None;
                self.model.activity = message;
            } else {
                let label = backup.validation.status_label();
                self.sync_workbench.error = None;
                let notice = format!("预览模式：{name} · {label}（未读取磁盘）");
                self.sync_workbench.notice = Some(notice.clone());
                self.model.activity = notice;
            }
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.validate_managed_backup_blocking(&name) {
                Ok(validated) => {
                    if let Some(existing) = self
                        .sync_workbench
                        .backups
                        .iter_mut()
                        .find(|backup| backup.name == name)
                    {
                        existing.validation = validated.validation.clone();
                    } else {
                        self.sync_workbench.backups.push(validated.clone());
                    }
                    if let Some(reason) = validated.validation.failure_reason() {
                        let message = format!("托管备份校验失败 ({name}): {reason}");
                        self.sync_workbench.error = Some(message.clone());
                        self.sync_workbench.notice = None;
                        self.model.activity = message;
                    } else {
                        self.sync_workbench.error = None;
                        let notice = format!("{} · {name}", validated.validation.status_label());
                        self.sync_workbench.notice = Some(notice.clone());
                        self.model.activity = notice;
                    }
                }
                Err(error) => {
                    let message = format!("校验托管备份失败 ({}): {error}", error.code());
                    self.sync_workbench.error = Some(message.clone());
                    self.sync_workbench.notice = None;
                    self.model.activity = message;
                }
            }
        } else {
            self.sync_workbench.error = Some("只有已解锁的本地工作区可以校验托管备份".to_owned());
            self.sync_workbench.notice = None;
        }
        cx.notify();
    }

    pub(super) fn sync_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let target_count = self.sync_workbench.targets.len();
        let online_targets = self
            .sync_workbench
            .targets
            .iter()
            .filter(|target| target.enabled)
            .count();
        let backup_count = self.sync_workbench.backups.len();
        let total_backup_bytes = self
            .sync_workbench
            .backups
            .iter()
            .fold(0_u64, |total, backup| {
                total.saturating_add(backup.size_bytes)
            });

        let mut root = v_flex()
            .id("sync-view")
            .flex_1()
            .min_w(px(0.))
            .min_h_0()
            .h_full()
            .gap(px(12.))
            .bg(theme::canvas())
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(11.))
                    .px(px(20.))
                    .pt(px(16.))
                    .pb(px(2.))
                    .child(icon_tile(IconName::CloudSync, theme::accent(), 38.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child("云同步与备份"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme::text_muted())
                                    .child(format!(
                                        "{} 个同步目标（{} 个启用） · {} 份托管备份 · {}",
                                        target_count,
                                        online_targets,
                                        backup_count,
                                        sync_format_bytes(total_backup_bytes)
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(999.))
                            .bg(if self.sync_workbench.preview {
                                theme::warning().opacity(0.10)
                            } else {
                                theme::success().opacity(0.10)
                            })
                            .border_1()
                            .border_color(if self.sync_workbench.preview {
                                theme::warning().opacity(0.25)
                            } else {
                                theme::success().opacity(0.25)
                            })
                            .text_size(px(10.))
                            .font_medium()
                            .text_color(if self.sync_workbench.preview {
                                theme::warning()
                            } else {
                                theme::success()
                            })
                            .child(if self.sync_workbench.preview {
                                "可交互预览"
                            } else {
                                "本地加密存储"
                            }),
                    )
                    .child(
                        Button::new("sync-refresh")
                            .secondary()
                            .h(px(30.))
                            .px(px(10.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.refresh_sync(window, cx);
                            }))
                            .label("刷新"),
                    ),
            );

        if self.sync_workbench.preview {
            root = root.child(
                div()
                    .id("sync-preview-banner")
                    .px(px(20.))
                    .child(notice_banner(
                        theme::warning(),
                        IconName::Info,
                        "预览模式：目标、连接测试、同步与托管备份操作仅在内存中模拟，不会访问远端或写入磁盘。",
                    ))
                    .test_support(),
            );
        }
        if let Some(error) = self.sync_workbench.error.clone() {
            root = root.child(
                div()
                    .id("sync-error")
                    .px(px(20.))
                    .child(notice_banner(theme::danger(), IconName::CircleAlert, error))
                    .test_support(),
            );
        }
        if let Some(notice) = self.sync_workbench.notice.clone() {
            root = root.child(
                div()
                    .id("sync-notice")
                    .px(px(20.))
                    .child(notice_banner(
                        theme::success(),
                        IconName::CircleCheck,
                        notice,
                    ))
                    .test_support(),
            );
        }

        let mut target_list = v_flex()
            .id("sync-target-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(12.))
            .gap(px(10.))
            .test_support();
        if self.sync_workbench.targets.is_empty() {
            target_list = target_list.child(
                v_flex()
                    .id("sync-target-empty")
                    .flex_1()
                    .min_h(px(300.))
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .child(icon_tile(IconName::CloudOff, theme::text_muted(), 44.))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_semibold()
                            .text_color(theme::text_body())
                            .child("还没有云同步目标"),
                    )
                    .child(
                        div()
                            .max_w(px(360.))
                            .text_center()
                            .text_size(px(10.5))
                            .text_color(theme::text_muted())
                            .child("先配置 WebDAV、GitHub Gist、Gitea、GitLab、Gitee、CNB 或 S3 兼容目标；同步载荷与目标配置都会使用口令加密。"),
                    )
                    .child(
                        Button::new("sync-target-empty-new")
                            .primary()
                            .h(px(32.))
                            .px(px(12.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_sync_target_editor(None, window, cx);
                            }))
                            .label("新建同步目标"),
                    )
                    .test_support(),
            );
        } else {
            target_list = target_list.children(
                self.sync_workbench
                    .targets
                    .iter()
                    .map(|target| self.sync_target_card(target, cx)),
            );
        }

        let target_panel = v_flex()
            .flex_1()
            .min_w(px(0.))
            .min_h_0()
            .h_full()
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface())
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(9.))
                    .px(px(14.))
                    .py(px(11.))
                    .border_b_1()
                    .border_color(theme::hairline_soft())
                    .child(theme::icon(IconName::Cloud, 15., theme::blue()))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child("云同步目标"),
                    )
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(999.))
                            .bg(theme::surface_raised())
                            .text_size(px(9.5))
                            .text_color(theme::text_muted())
                            .child(target_count.to_string()),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("sync-target-new")
                            .primary()
                            .h(px(30.))
                            .px(px(10.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_sync_target_editor(None, window, cx);
                            }))
                            .label("新建目标"),
                    ),
            )
            .child(target_list);

        let mut backup_rows = v_flex()
            .id("managed-backup-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(7.))
            .p(px(10.))
            .test_support();
        if self.sync_workbench.backups.is_empty() {
            backup_rows = backup_rows.child(
                v_flex()
                    .id("managed-backup-empty")
                    .flex_1()
                    .min_h(px(150.))
                    .items_center()
                    .justify_center()
                    .gap(px(7.))
                    .child(icon_tile(
                        IconName::DatabaseBackup,
                        theme::text_muted(),
                        38.,
                    ))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_semibold()
                            .text_color(theme::text_body())
                            .child("暂无托管备份"),
                    )
                    .child(
                        div()
                            .max_w(px(300.))
                            .text_center()
                            .text_size(px(10.5))
                            .text_color(theme::text_muted())
                            .child("创建独立口令加密的本地备份，恢复前会自动保存当前工作区快照。"),
                    )
                    .test_support(),
            );
        } else {
            backup_rows = backup_rows.children(
                self.sync_workbench
                    .backups
                    .iter()
                    .enumerate()
                    .map(|(index, backup)| self.managed_backup_row(index, backup, cx)),
            );
        }

        let backup_panel = v_flex()
            .w(px(430.))
            .flex_shrink_0()
            .min_h_0()
            .h_full()
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface())
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(9.))
                    .px(px(14.))
                    .py(px(11.))
                    .border_b_1()
                    .border_color(theme::hairline_soft())
                    .child(theme::icon(IconName::DatabaseBackup, 15., theme::violet()))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child("托管加密备份"),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("managed-backup-create")
                            .primary()
                            .h(px(30.))
                            .px(px(10.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_managed_backup_create(window, cx);
                            }))
                            .label("新建备份"),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(6.))
                    .px(px(12.))
                    .py(px(7.))
                    .bg(theme::surface_inset().opacity(0.55))
                    .border_b_1()
                    .border_color(theme::hairline_soft())
                    .child(theme::icon(IconName::Folder, 11., theme::text_faint()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child(self.sync_workbench.directory_label.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child(format!("{backup_count} 份")),
                    ),
            )
            .child(
                v_flex()
                    .id("managed-backup-policy")
                    .flex_shrink_0()
                    .mx(px(10.))
                    .my(px(9.))
                    .p(px(10.))
                    .gap(px(8.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(theme::hairline_soft())
                    .bg(theme::surface_inset().opacity(0.45))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(theme::icon(IconName::ShieldCheck, 12., theme::text_muted()))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_semibold()
                                    .text_color(theme::text_body())
                                    .child("保留策略"),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child("始终保留最新一份"),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_end()
                            .gap(px(7.))
                            .child(
                                div().flex_1().min_w(px(0.)).child(sync_form_field(
                                    "数量",
                                    Input::new(
                                        self.sync_workbench
                                            .policy_count_input
                                            .as_ref()
                                            .expect("sync policy count input"),
                                    )
                                    .id("managed-backup-policy-count")
                                    .w_full(),
                                )),
                            )
                            .child(
                                div().flex_1().min_w(px(0.)).child(sync_form_field(
                                    "容量 GiB",
                                    Input::new(
                                        self.sync_workbench
                                            .policy_gib_input
                                            .as_ref()
                                            .expect("sync policy gib input"),
                                    )
                                    .id("managed-backup-policy-gib")
                                    .w_full(),
                                )),
                            )
                            .child(
                                div().flex_1().min_w(px(0.)).child(sync_form_field(
                                    "保留天数",
                                    Input::new(
                                        self.sync_workbench
                                            .policy_days_input
                                            .as_ref()
                                            .expect("sync policy days input"),
                                    )
                                    .id("managed-backup-policy-days")
                                    .w_full(),
                                )),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(7.))
                            .child(
                                Button::new("managed-backup-policy-save")
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(9.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_sync_policy(window, cx);
                                    }))
                                    .label("保存策略"),
                            )
                            .child(
                                Button::new("managed-backup-prune")
                                    .ghost()
                                    .h(px(28.))
                                    .px(px(9.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.prune_sync_backups(cx);
                                    }))
                                    .label("按策略清理"),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child(format!(
                                        "当前占用 {}",
                                        sync_format_bytes(total_backup_bytes)
                                    )),
                            ),
                    ),
            )
            .child(backup_rows);

        root.child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .gap(px(12.))
                .px(px(20.))
                .pb(px(16.))
                .child(target_panel)
                .child(backup_panel),
        )
        .test_support()
        .into_any_element()
    }

    fn sync_schedule_summary(&self, target: &SyncTargetConfig) -> String {
        let Some(interval_minutes) = target.interval_minutes else {
            return if target.enabled {
                "自动同步：仅手动触发".to_owned()
            } else {
                "目标已暂停 · 自动同步关闭".to_owned()
            };
        };
        if !target.enabled {
            return format!("目标已暂停 · 原周期 {interval_minutes} 分钟");
        }
        let status: Option<SyncScheduleStatus> =
            self.sync_workbench.scheduler.target_status(&target.id);
        if status.as_ref().is_some_and(|status| status.running) {
            return format!("自动同步进行中… · 每 {interval_minutes} 分钟");
        }
        let now = preview_now_ms();
        let interval_ms = i64::from(interval_minutes).saturating_mul(60_000);
        let next_run = if self.sync_workbench.preview {
            target.last_synced_at.map_or_else(
                || now.saturating_add(interval_ms),
                |last| last.saturating_add(interval_ms),
            )
        } else {
            status
                .as_ref()
                .and_then(|status| status.next_run_at_ms)
                .or_else(|| {
                    target
                        .last_synced_at
                        .map(|last| last.saturating_add(interval_ms))
                })
                .unwrap_or_else(|| now.saturating_add(interval_ms))
        };
        let mut summary = if next_run <= now {
            format!(
                "自动同步：等待执行（计划 {} UTC） · 每 {interval_minutes} 分钟",
                format_time_ms(Some(next_run))
            )
        } else {
            format!(
                "下次自动同步：{} UTC（约 {}） · 每 {interval_minutes} 分钟",
                format_time_ms(Some(next_run)),
                sync_relative_delay(next_run.saturating_sub(now))
            )
        };
        if let Some(status) = status
            && status.consecutive_failures > 0
        {
            let failure_code = status.last_error_code.as_deref().unwrap_or("SYNC_FAILED");
            summary.push_str(&format!(
                " · {} 次失败（{failure_code}）{}",
                status.consecutive_failures,
                if status.retry_exhausted {
                    "，已达重试上限"
                } else {
                    "，退避重试中"
                }
            ));
        }
        summary
    }

    fn sync_target_card(&self, target: &SyncTargetConfig, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.sync_workbench.busy.as_ref().map(|busy| busy.kind);
        let is_busy = self
            .sync_workbench
            .busy
            .as_ref()
            .is_some_and(|busy| busy.target_id == target.id);
        let any_busy = self.sync_workbench.busy.is_some();
        let connection = self
            .sync_workbench
            .connection_states
            .get(&target.id)
            .cloned()
            .unwrap_or(SyncConnectionState::Untested);
        let (status_tone, status_icon, status_label) = match &connection {
            SyncConnectionState::Untested => (
                theme::text_faint(),
                IconName::CircleDashed,
                "尚未测试连接".to_owned(),
            ),
            SyncConnectionState::Testing => (
                theme::warning(),
                IconName::LoaderCircle,
                if busy == Some(SyncBusyKind::Sync) {
                    "正在同步并验证远端…".to_owned()
                } else {
                    "正在测试连接…".to_owned()
                },
            ),
            SyncConnectionState::Connected(message) => {
                (theme::success(), IconName::CircleCheck, message.clone())
            }
            SyncConnectionState::Failed(message) => {
                (theme::danger(), IconName::CircleAlert, message.clone())
            }
        };
        let provider_tone = match target.provider_kind() {
            SyncProviderKind::WebDav => theme::blue(),
            SyncProviderKind::GitHubGist => theme::violet(),
            SyncProviderKind::Gitea => theme::success(),
            SyncProviderKind::GitLab => theme::warning(),
            SyncProviderKind::Gitee => theme::danger(),
            SyncProviderKind::Cnb => theme::blue(),
            SyncProviderKind::S3 => theme::warning(),
        };
        let provider_icon = match target.provider_kind() {
            SyncProviderKind::WebDav => IconName::Cloud,
            SyncProviderKind::GitHubGist => IconName::FileCode,
            SyncProviderKind::Gitea => IconName::Server,
            SyncProviderKind::GitLab => IconName::FolderOpen,
            SyncProviderKind::Gitee => IconName::Server,
            SyncProviderKind::Cnb => IconName::Cloud,
            SyncProviderKind::S3 => IconName::Database,
        };
        let target_id = target.id.clone();
        let edit_target = target.clone();
        let delete_id = target.id.clone();
        let confirm_delete_id = target.id.clone();
        let test_id = target.id.clone();
        let run_id = target.id.clone();
        let toggle_id = target.id.clone();
        let deleting = self
            .sync_workbench
            .delete_target_confirm
            .as_ref()
            .is_some_and(|id| id == &target.id);
        let conflicts = target.last_conflicts.unwrap_or(0);
        let conflict_details = &target.last_conflict_details;
        let conflicts_expanded =
            conflicts > 0 && self.sync_workbench.expanded_conflicts.contains(&target.id);
        let conflict_toggle_id = target.id.clone();
        let schedule_summary = self.sync_schedule_summary(target);
        let schedule_status = self.sync_workbench.scheduler.target_status(&target.id);
        let scheduler_running = schedule_status
            .as_ref()
            .is_some_and(|status| status.running);
        let scope_summary = sync_scope_summary(&target.scopes);
        let last_summary = match (target.last_synced_at, target.last_result.as_deref()) {
            (Some(at), Some(result)) => format!("{} · {}", format_time_ms(Some(at)), result),
            (Some(at), None) => format!("{} · 已完成同步", format_time_ms(Some(at))),
            (None, Some(result)) => result.to_owned(),
            (None, None) => "尚未同步".to_owned(),
        };

        let mut card = v_flex()
            .id(format!("sync-target-{}", target.id))
            .flex_shrink_0()
            .p(px(12.))
            .gap(px(9.))
            .rounded(px(11.))
            .border_1()
            .border_color(if target.enabled {
                theme::hairline_soft()
            } else {
                theme::hairline().opacity(0.65)
            })
            .bg(if target.enabled {
                theme::surface_raised().opacity(0.52)
            } else {
                theme::surface_inset().opacity(0.55)
            })
            .child(
                h_flex()
                    .items_center()
                    .gap(px(9.))
                    .child(icon_tile(provider_icon, provider_tone, 34.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(3.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .max_w(px(220.))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(13.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child(target.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.))
                                            .py(px(1.))
                                            .rounded(px(5.))
                                            .bg(provider_tone.opacity(0.10))
                                            .text_size(px(9.))
                                            .font_medium()
                                            .text_color(provider_tone)
                                            .child(target.provider_kind().label()),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.))
                                            .py(px(1.))
                                            .rounded(px(5.))
                                            .bg(theme::surface_inset())
                                            .text_size(px(9.))
                                            .text_color(theme::text_muted())
                                            .child(target.mode.label()),
                                    ),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child(sync_provider_summary(&target.provider)),
                            ),
                    )
                    .child(
                        div()
                            .px(px(7.))
                            .py(px(3.))
                            .rounded(px(999.))
                            .bg(if target.enabled {
                                theme::success().opacity(0.10)
                            } else {
                                theme::surface_inset()
                            })
                            .text_size(px(9.5))
                            .font_medium()
                            .text_color(if target.enabled {
                                theme::success()
                            } else {
                                theme::text_faint()
                            })
                            .child(if target.enabled {
                                "已启用"
                            } else {
                                "已暂停"
                            }),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        div()
                            .id(format!("sync-target-status-{}", target.id))
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(theme::icon(status_icon, 12., status_tone))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(10.5))
                                    .text_color(status_tone)
                                    .child(status_label),
                            )
                            .test_support(),
                    )
                    .child(if conflicts > 0 {
                        Button::new(format!("sync-conflicts-{}", target.id))
                            .ghost()
                            .h(px(23.))
                            .px(px(6.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_sync_conflicts(conflict_toggle_id.clone(), cx);
                            }))
                            .child(
                                div()
                                    .px(px(3.))
                                    .py(px(1.))
                                    .rounded(px(5.))
                                    .bg(theme::warning().opacity(0.12))
                                    .text_size(px(9.5))
                                    .text_color(theme::warning())
                                    .child(format!(
                                        "冲突 {conflicts} · {}",
                                        if conflicts_expanded {
                                            "收起"
                                        } else {
                                            "详情"
                                        }
                                    )),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .bg(theme::surface_inset())
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child("冲突 0")
                            .into_any_element()
                    }),
            )
            .child(
                v_flex()
                    .gap(px(3.))
                    .child(
                        h_flex()
                            .gap(px(5.))
                            .items_center()
                            .child(theme::icon(IconName::Clock, 10., theme::text_faint()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(10.))
                                    .text_color(theme::text_muted())
                                    .child(last_summary),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child(scope_summary),
                    )
                    .child(
                        h_flex()
                            .id(format!("sync-target-schedule-{}", target.id))
                            .items_center()
                            .gap(px(5.))
                            .child(theme::icon(
                                IconName::Repeat,
                                10.,
                                if target.enabled {
                                    theme::accent()
                                } else {
                                    theme::text_faint()
                                },
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_muted())
                                    .child(schedule_summary),
                            )
                            .test_support(),
                    ),
            )
            .when(conflicts_expanded, |card| {
                let mut conflict_list = v_flex()
                    .id(format!("sync-conflict-list-{}", target.id))
                    .gap(px(5.))
                    .p(px(8.))
                    .rounded(px(8.))
                    .bg(theme::warning().opacity(0.06))
                    .border_1()
                    .border_color(theme::warning().opacity(0.20))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_medium()
                            .text_color(theme::warning())
                            .child(format!(
                                "最近一次同步保留了 {} 条冲突摘要（不含载荷内容）",
                                conflicts
                            )),
                    );
                if conflict_details.is_empty() {
                    conflict_list = conflict_list.child(
                        div()
                            .id(format!("sync-conflict-row-{}-0", target.id))
                            .text_size(px(9.5))
                            .text_color(theme::text_muted())
                            .child("该目标是旧版同步记录，未保存冲突明细；下次同步会生成脱敏摘要。")
                            .test_support(),
                    );
                } else {
                    conflict_list = conflict_list.children(
                        conflict_details.iter().enumerate().map(|(index, detail)| {
                            h_flex()
                                .id(format!("sync-conflict-row-{}-{index}", target.id))
                                .items_start()
                                .gap(px(7.))
                                .p(px(6.))
                                .rounded(px(6.))
                                .bg(theme::surface_inset().opacity(0.70))
                                .child(
                                    div()
                                        .w(px(18.))
                                        .flex_shrink_0()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_size(px(9.))
                                        .text_color(theme::text_faint())
                                        .child(format!("{:02}", index + 1)),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .font_family(cx.theme().mono_font_family.clone())
                                                .text_size(px(9.5))
                                                .text_color(theme::text_body())
                                                .child(format!(
                                                    "{} / {}",
                                                    detail.collection(),
                                                    detail.record_id()
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(9.))
                                                .text_color(theme::text_muted())
                                                .child(format!(
                                                    "{} · 保留 {} UTC · 丢弃 {} UTC · 记录 {} UTC",
                                                    detail.winner_label(),
                                                    format_time_ms(Some(detail.kept_at_ms)),
                                                    format_time_ms(Some(detail.rejected_at_ms)),
                                                    format_time_ms(Some(detail.resolved_at_ms))
                                                )),
                                        ),
                                )
                                .test_support()
                        }),
                    );
                }
                card.child(conflict_list.test_support())
            })
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Button::new(format!("sync-target-test-{test_id}"))
                            .secondary()
                            .h(px(28.))
                            .px(px(8.))
                            .disabled(any_busy || scheduler_running)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.test_sync_target(test_id.clone(), cx);
                            }))
                            .child(div().text_size(px(10.5)).child(
                                if is_busy && busy == Some(SyncBusyKind::Test) {
                                    "测试中…"
                                } else {
                                    "测试连接"
                                },
                            )),
                    )
                    .child(
                        Button::new(format!("sync-target-run-{run_id}"))
                            .primary()
                            .h(px(28.))
                            .px(px(9.))
                            .disabled(any_busy || !target.enabled || scheduler_running)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.run_sync_target(run_id.clone(), cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_semibold()
                                    .text_color(if target.enabled {
                                        theme::accent_ink()
                                    } else {
                                        theme::text_faint()
                                    })
                                    .child(
                                        if (is_busy && busy == Some(SyncBusyKind::Sync))
                                            || scheduler_running
                                        {
                                            "同步中…"
                                        } else {
                                            "立即同步"
                                        },
                                    ),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new(format!("sync-target-toggle-{toggle_id}"))
                            .ghost()
                            .h(px(28.))
                            .px(px(7.))
                            .disabled(any_busy || scheduler_running)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_sync_target_enabled(toggle_id.clone(), cx);
                            }))
                            .label(if target.enabled { "暂停" } else { "启用" }),
                    )
                    .child(
                        Button::new(format!("sync-target-edit-{}", target.id))
                            .ghost()
                            .h(px(28.))
                            .px(px(7.))
                            .disabled(any_busy || scheduler_running)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_sync_target_editor(Some(&edit_target), window, cx);
                            }))
                            .label("编辑"),
                    )
                    .child(
                        Button::new(format!("sync-target-delete-{delete_id}"))
                            .ghost()
                            .h(px(28.))
                            .px(px(7.))
                            .disabled(any_busy || scheduler_running)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_delete_sync_target(delete_id.clone(), cx);
                            }))
                            .child(theme::icon(IconName::Trash, 12., theme::danger())),
                    ),
            );
        if deleting {
            card = card.child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .p(px(8.))
                    .rounded(px(8.))
                    .bg(theme::danger().opacity(0.08))
                    .border_1()
                    .border_color(theme::danger().opacity(0.30))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(10.))
                            .text_color(theme::danger())
                            .child("删除会清除该目标已保存的同步口令与凭据，但不删除远端数据。"),
                    )
                    .child(
                        Button::new(format!("sync-target-delete-cancel-{target_id}"))
                            .ghost()
                            .h(px(26.))
                            .px(px(8.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_delete_sync_target(cx);
                            }))
                            .label("取消"),
                    )
                    .child(
                        Button::new(format!("sync-target-delete-confirm-{confirm_delete_id}"))
                            .primary()
                            .h(px(26.))
                            .px(px(8.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm_delete_sync_target(confirm_delete_id.clone(), cx);
                            }))
                            .label("确认删除"),
                    ),
            );
        }
        card.test_support().into_any_element()
    }

    fn managed_backup_row(
        &self,
        index: usize,
        backup: &ManagedBackupFile,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = backup.name.clone();
        let restore_name = backup.name.clone();
        let verify_name = backup.name.clone();
        let delete_name = backup.name.clone();
        let validation_label = backup.validation.status_label().to_owned();
        let validation_reason = backup.validation.failure_reason().map(str::to_owned);
        let validation_sha = backup
            .validation
            .sha256()
            .map(|digest| digest.chars().take(12).collect::<String>());
        let (validation_tone, validation_icon) = if backup.validation.is_valid() {
            (theme::success(), IconName::ShieldCheck)
        } else if validation_reason.is_some() {
            (theme::danger(), IconName::CircleAlert)
        } else {
            (theme::text_faint(), IconName::CircleDashed)
        };
        let confirming = self
            .sync_workbench
            .delete_backup_confirm
            .as_ref()
            .is_some_and(|pending| pending == &backup.name);
        let mut row = v_flex()
            .id(format!("managed-backup-row-{index}"))
            .flex_shrink_0()
            .gap(px(8.))
            .p(px(9.))
            .rounded(px(9.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface_raised().opacity(0.46))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon_tile(IconName::Archive, theme::violet(), 31.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(3.))
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(px(10.))
                                    .text_color(theme::text_body())
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child(format!(
                                        "{} · {} UTC · AES-256-GCM + scrypt",
                                        sync_format_bytes(backup.size_bytes),
                                        format_time_ms(Some(backup.modified_ms))
                                    )),
                            ),
                    )
                    .child(
                        Button::new(format!("managed-backup-restore-{index}"))
                            .secondary()
                            .h(px(27.))
                            .px(px(8.))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_managed_backup_restore(restore_name.clone(), window, cx);
                            }))
                            .label("恢复"),
                    )
                    .child(
                        Button::new(format!("managed-backup-verify-{index}"))
                            .ghost()
                            .h(px(27.))
                            .px(px(6.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.verify_managed_backup(verify_name.clone(), cx);
                            }))
                            .label("校验"),
                    )
                    .child(
                        Button::new(format!("managed-backup-delete-{index}"))
                            .ghost()
                            .h(px(27.))
                            .px(px(7.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_delete_managed_backup(delete_name.clone(), cx);
                            }))
                            .child(theme::icon(IconName::Trash, 12., theme::danger())),
                    ),
            )
            .child(
                h_flex()
                    .id(format!("managed-backup-validation-{index}"))
                    .items_center()
                    .gap(px(5.))
                    .child(theme::icon(validation_icon, 11., validation_tone))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(9.5))
                            .text_color(validation_tone)
                            .child(match validation_sha {
                                Some(digest) => {
                                    format!("{validation_label} · SHA-256 {digest}…")
                                }
                                None => validation_label,
                            }),
                    )
                    .test_support(),
            )
            .when(validation_reason.is_some(), |row| {
                row.child(
                    div()
                        .id(format!("managed-backup-validation-reason-{index}"))
                        .w_full()
                        .text_size(px(9.5))
                        .text_color(theme::danger())
                        .child(validation_reason.unwrap_or_default())
                        .test_support(),
                )
            });
        if confirming {
            row = row.child(
                h_flex()
                    .items_center()
                    .gap(px(7.))
                    .p(px(7.))
                    .rounded(px(7.))
                    .bg(theme::danger().opacity(0.08))
                    .border_1()
                    .border_color(theme::danger().opacity(0.28))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(9.5))
                            .text_color(theme::danger())
                            .child("删除后无法恢复；工作区现有数据不受影响。"),
                    )
                    .child(
                        Button::new("managed-backup-delete-cancel")
                            .ghost()
                            .h(px(25.))
                            .px(px(7.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_delete_managed_backup(cx);
                            }))
                            .label("取消"),
                    )
                    .child(
                        Button::new("managed-backup-delete-confirm")
                            .primary()
                            .h(px(25.))
                            .px(px(8.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_delete_managed_backup(cx);
                            }))
                            .label("确认删除"),
                    ),
            );
        }
        row.test_support().into_any_element()
    }

    pub(super) fn sync_target_editor_overlay(
        &self,
        editor: &SyncTargetEditor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_edit = editor.existing.is_some();
        let title = if is_edit {
            "编辑同步目标"
        } else {
            "新建同步目标"
        };
        let subtitle = if is_edit {
            "修改远端字段、口令或同步范围；敏感字段留空可保留已保存值。"
        } else {
            "配置加密同步载荷的远端与范围。目标配置和同步载荷均使用口令加密。"
        };

        let mut form = v_flex()
            .id("sync-target-form")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(18.))
            .gap(px(12.));
        if let Some(error) = editor.error.clone() {
            form = form.child(
                div()
                    .id("sync-target-error")
                    .w_full()
                    .child(notice_banner(theme::danger(), IconName::CircleAlert, error))
                    .test_support(),
            );
        }
        form = form
            .child(
                h_flex()
                    .items_end()
                    .gap(px(10.))
                    .child(div().flex_1().min_w(px(0.)).child(sync_form_field(
                        "目标名称 *",
                        Input::new(&editor.name).id("sync-target-name").w_full(),
                    )))
                    .child(self.sync_flag_toggle(
                        editor,
                        SyncFlag::Enabled,
                        "sync-target-enabled",
                        if editor.enabled {
                            "目标已启用"
                        } else {
                            "目标已暂停"
                        },
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .items_end()
                    .gap(px(10.))
                    .child(
                        div().w(px(230.)).flex_shrink_0().child(sync_form_field(
                            "自动同步周期（分钟）",
                            Input::new(&editor.interval_minutes)
                                .id("sync-interval-minutes")
                                .w_full(),
                        )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .pb(px(5.))
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child("留空或填 0 仅手动同步；自动周期可填 5–10080 分钟（最长 7 天）。失败会指数退避并限制重试次数。"),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(theme::text_muted())
                            .child("同步服务"),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(4.))
                            .p(px(3.))
                            .rounded(px(9.))
                            .bg(theme::surface_inset())
                            .border_1()
                            .border_color(theme::hairline_soft())
                            .child(self.sync_provider_chip(
                                editor,
                                SyncProviderKind::WebDav,
                                "sync-provider-webdav",
                                cx,
                            ))
                            .child(self.sync_provider_chip(
                                editor,
                                SyncProviderKind::GitHubGist,
                                "sync-provider-github-gist",
                                cx,
                            ))
                            .child(self.sync_provider_chip(
                                editor,
                                SyncProviderKind::Gitea,
                                "sync-provider-gitea",
                                cx,
                            ))
                            .child(self.sync_provider_chip(
                                editor,
                                SyncProviderKind::GitLab,
                                "sync-provider-gitlab",
                                cx,
                            ))
                            .child(self.sync_provider_chip(
                                editor,
                                SyncProviderKind::Gitee,
                                "sync-provider-gitee",
                                cx,
                            ))
                            .child(self.sync_provider_chip(
                                editor,
                                SyncProviderKind::Cnb,
                                "sync-provider-cnb",
                                cx,
                            ))
                            .child(self.sync_provider_chip(
                                editor,
                                SyncProviderKind::S3,
                                "sync-provider-s3",
                                cx,
                            )),
                    ),
            );

        form = match editor.kind {
            SyncProviderKind::WebDav => form
                .child(sync_form_field(
                    "WebDAV 文件地址 *",
                    Input::new(&editor.webdav_endpoint)
                        .id("sync-provider-endpoint")
                        .w_full(),
                ))
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "用户名",
                                Input::new(&editor.webdav_username)
                                    .id("sync-provider-username")
                                    .w_full(),
                            )),
                        )
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "密码",
                                Input::new(&editor.webdav_password)
                                    .id("sync-provider-password")
                                    .w_full(),
                            )),
                        ),
                )
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().w(px(170.)).flex_shrink_0().child(sync_form_field(
                                "超时（秒）",
                                Input::new(&editor.timeout_secs)
                                    .id("sync-provider-timeout")
                                    .w_full(),
                            )),
                        )
                        .child(self.sync_flag_toggle(
                            editor,
                            SyncFlag::InsecureHttp,
                            "sync-provider-insecure",
                            "允许明文 HTTP",
                            cx,
                        )),
                ),
            SyncProviderKind::GitHubGist => form
                .child(sync_form_field(
                    "GitHub Token *",
                    Input::new(&editor.gist_token)
                        .id("sync-gist-token")
                        .w_full(),
                ))
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(div().flex_1().min_w(px(0.)).child(sync_form_field(
                            "Gist ID（可选）",
                            Input::new(&editor.gist_id).id("sync-gist-id").w_full(),
                        )))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "Gist 文件名 *",
                                Input::new(&editor.gist_filename)
                                    .id("sync-gist-filename")
                                    .w_full(),
                            )),
                        ),
                )
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "GitHub API 地址 *",
                                Input::new(&editor.gist_api_base)
                                    .id("sync-gist-api-base")
                                    .w_full(),
                            )),
                        )
                        .child(
                            div().w(px(140.)).flex_shrink_0().child(sync_form_field(
                                "超时（秒）",
                                Input::new(&editor.timeout_secs)
                                    .id("sync-provider-timeout")
                                    .w_full(),
                            )),
                        ),
                )
                .child(self.sync_flag_toggle(
                    editor,
                    SyncFlag::InsecureHttp,
                    "sync-provider-insecure",
                    "允许明文 HTTP（仅自建测试环境）",
                    cx,
                )),
            SyncProviderKind::Gitea => form
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "Gitea Endpoint *",
                                Input::new(&editor.gitea_endpoint)
                                    .id("sync-gitea-endpoint")
                                    .w_full(),
                            )),
                        )
                        .child(
                            div().w(px(140.)).flex_shrink_0().child(sync_form_field(
                                "超时（秒）",
                                Input::new(&editor.timeout_secs)
                                    .id("sync-provider-timeout")
                                    .w_full(),
                            )),
                        ),
                )
                .child(sync_form_field(
                    "Gitea Token *",
                    Input::new(&editor.gitea_token)
                        .id("sync-gitea-token")
                        .w_full(),
                ))
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "Owner *",
                                Input::new(&editor.gitea_owner)
                                    .id("sync-gitea-owner")
                                    .w_full(),
                            )),
                        )
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "Repository *",
                                Input::new(&editor.gitea_repo)
                                    .id("sync-gitea-repo")
                                    .w_full(),
                            )),
                        ),
                )
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "同步文件路径 *",
                                Input::new(&editor.gitea_file)
                                    .id("sync-gitea-file")
                                    .w_full(),
                            )),
                        )
                        .child(
                            div().w(px(190.)).flex_shrink_0().child(sync_form_field(
                                "分支 *",
                                Input::new(&editor.gitea_branch)
                                    .id("sync-gitea-branch")
                                    .w_full(),
                            )),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child("文件路径必须为仓库内相对路径；留空 Token 仅用于编辑时保留原值。"),
                        )
                        .child(self.sync_flag_toggle(
                            editor,
                            SyncFlag::InsecureHttp,
                            "sync-provider-insecure",
                            "允许明文 HTTP（仅自建测试环境）",
                            cx,
                        )),
                ),
            SyncProviderKind::GitLab => form
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "GitLab Endpoint *",
                                Input::new(&editor.gitlab_endpoint)
                                    .id("sync-gitlab-endpoint")
                                    .w_full(),
                            )),
                        )
                        .child(
                            div().w(px(140.)).flex_shrink_0().child(sync_form_field(
                                "超时（秒）",
                                Input::new(&editor.timeout_secs)
                                    .id("sync-provider-timeout")
                                    .w_full(),
                            )),
                        ),
                )
                .child(sync_form_field(
                    "GitLab Token *",
                    Input::new(&editor.gitlab_token)
                        .id("sync-gitlab-token")
                        .w_full(),
                ))
                .child(sync_form_field(
                    "项目路径或 ID *",
                    Input::new(&editor.gitlab_project)
                        .id("sync-gitlab-project")
                        .w_full(),
                ))
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "同步文件路径 *",
                                Input::new(&editor.gitlab_file)
                                    .id("sync-gitlab-file")
                                    .w_full(),
                            )),
                        )
                        .child(
                            div().w(px(190.)).flex_shrink_0().child(sync_form_field(
                                "分支 *",
                                Input::new(&editor.gitlab_branch)
                                    .id("sync-gitlab-branch")
                                    .w_full(),
                            )),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child("项目可填写 group/subgroup/project 或数字 ID；路径与分支会安全编码后访问 API v4。"),
                        )
                        .child(self.sync_flag_toggle(
                            editor,
                            SyncFlag::InsecureHttp,
                            "sync-provider-insecure",
                            "允许明文 HTTP（仅自建测试环境）",
                            cx,
                        )),
                ),
            SyncProviderKind::Gitee => form
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "Gitee Endpoint *",
                                Input::new(&editor.gitee_endpoint)
                                    .id("sync-gitee-endpoint")
                                    .w_full(),
                            )),
                        )
                        .child(
                            div().w(px(140.)).flex_shrink_0().child(sync_form_field(
                                "超时（秒）",
                                Input::new(&editor.timeout_secs)
                                    .id("sync-provider-timeout")
                                    .w_full(),
                            )),
                        ),
                )
                .child(sync_form_field(
                    "Gitee Token *",
                    Input::new(&editor.gitee_token)
                        .id("sync-gitee-token")
                        .w_full(),
                ))
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "Owner *",
                                Input::new(&editor.gitee_owner)
                                    .id("sync-gitee-owner")
                                    .w_full(),
                            )),
                        )
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "Repository *",
                                Input::new(&editor.gitee_repo)
                                    .id("sync-gitee-repo")
                                    .w_full(),
                            )),
                        ),
                )
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "同步文件路径 *",
                                Input::new(&editor.gitee_file)
                                    .id("sync-gitee-file")
                                    .w_full(),
                            )),
                        )
                        .child(
                            div().w(px(190.)).flex_shrink_0().child(sync_form_field(
                                "分支 *",
                                Input::new(&editor.gitee_branch)
                                    .id("sync-gitee-branch")
                                    .w_full(),
                            )),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child("通过 Gitee API v5 contents 端点在目标分支新建或条件更新文件；Token 仅用于当前请求并在错误中脱敏。"),
                        )
                        .child(self.sync_flag_toggle(
                            editor,
                            SyncFlag::InsecureHttp,
                            "sync-provider-insecure",
                            "允许明文 HTTP（仅自建测试环境）",
                            cx,
                        )),
                ),
            SyncProviderKind::Cnb => form
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "CNB Endpoint *",
                                Input::new(&editor.cnb_endpoint)
                                    .id("sync-cnb-endpoint")
                                    .w_full(),
                            )),
                        )
                        .child(
                            div().w(px(140.)).flex_shrink_0().child(sync_form_field(
                                "超时（秒）",
                                Input::new(&editor.timeout_secs)
                                    .id("sync-provider-timeout")
                                    .w_full(),
                            )),
                        ),
                )
                .child(sync_form_field(
                    "CNB Token *",
                    Input::new(&editor.cnb_token)
                        .id("sync-cnb-token")
                        .w_full(),
                ))
                .child(sync_form_field(
                    "仓库路径 group/repository *",
                    Input::new(&editor.cnb_project)
                        .id("sync-cnb-project")
                        .w_full(),
                ))
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "同步文件路径 *",
                                Input::new(&editor.cnb_file)
                                    .id("sync-cnb-file")
                                    .w_full(),
                            )),
                        )
                        .child(
                            div().w(px(190.)).flex_shrink_0().child(sync_form_field(
                                "分支 *",
                                Input::new(&editor.cnb_branch)
                                    .id("sync-cnb-branch")
                                    .w_full(),
                            )),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child("读取通过 CNB OpenAPI；写入按官方 Git 地址使用 HTTPS Smart HTTP（本机需安装 git），不会将令牌写入 URL 或命令参数。"),
                        )
                        .child(self.sync_flag_toggle(
                            editor,
                            SyncFlag::InsecureHttp,
                            "sync-provider-insecure",
                            "允许明文 HTTP（仅自建测试环境）",
                            cx,
                        )),
                ),
            SyncProviderKind::S3 => form
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "S3 Endpoint *",
                                Input::new(&editor.s3_endpoint)
                                    .id("sync-s3-endpoint")
                                    .w_full(),
                            )),
                        )
                        .child(div().w(px(150.)).flex_shrink_0().child(sync_form_field(
                            "Region *",
                            Input::new(&editor.s3_region).id("sync-s3-region").w_full(),
                        ))),
                )
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(div().flex_1().min_w(px(0.)).child(sync_form_field(
                            "Bucket *",
                            Input::new(&editor.s3_bucket).id("sync-s3-bucket").w_full(),
                        )))
                        .child(div().flex_1().min_w(px(0.)).child(sync_form_field(
                            "Object Key *",
                            Input::new(&editor.s3_key).id("sync-s3-key").w_full(),
                        ))),
                )
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(10.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "Access Key *",
                                Input::new(&editor.s3_access_key)
                                    .id("sync-s3-access-key")
                                    .w_full(),
                            )),
                        )
                        .child(
                            div().flex_1().min_w(px(0.)).child(sync_form_field(
                                "Secret Key *",
                                Input::new(&editor.s3_secret_key)
                                    .id("sync-s3-secret-key")
                                    .w_full(),
                            )),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div().w(px(140.)).flex_shrink_0().child(sync_form_field(
                                "超时（秒）",
                                Input::new(&editor.timeout_secs)
                                    .id("sync-provider-timeout")
                                    .w_full(),
                            )),
                        )
                        .child(self.sync_flag_toggle(
                            editor,
                            SyncFlag::PathStyle,
                            "sync-provider-path-style",
                            "Path-style 寻址",
                            cx,
                        ))
                        .child(self.sync_flag_toggle(
                            editor,
                            SyncFlag::InsecureHttp,
                            "sync-provider-insecure",
                            "允许明文 HTTP",
                            cx,
                        )),
                ),
        };

        form = form
            .child(
                v_flex()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(theme::text_muted())
                            .child("同步模式"),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(self.sync_mode_chip(
                                editor,
                                SyncMode::Bidirectional,
                                "sync-mode-bidirectional",
                                cx,
                            ))
                            .child(self.sync_mode_chip(
                                editor,
                                SyncMode::PullOnly,
                                "sync-mode-pull-only",
                                cx,
                            ))
                            .child(self.sync_mode_chip(
                                editor,
                                SyncMode::PushOnly,
                                "sync-mode-push-only",
                                cx,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .px(px(5.))
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child(match editor.mode {
                                        SyncMode::Bidirectional => {
                                            "合并远端并回写；冲突按混合逻辑时钟保留较新变更"
                                        }
                                        SyncMode::PullOnly => "只读取并合并远端，不修改远端数据",
                                        SyncMode::PushOnly => "只上传本地加密载荷，不应用远端数据",
                                    }),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .items_start()
                    .gap(px(10.))
                    .child(
                        div().flex_1().min_w(px(0.)).child(sync_form_field(
                            "同步口令 *",
                            Input::new(&editor.passphrase)
                                .id("sync-passphrase")
                                .w_full(),
                        )),
                    )
                    .child(
                        div().flex_1().min_w(px(0.)).child(sync_form_field(
                            "确认同步口令 *",
                            Input::new(&editor.passphrase_confirm)
                                .id("sync-passphrase-confirm")
                                .w_full(),
                        )),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_semibold()
                            .text_color(theme::text_body())
                            .child("同步范围"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child("默认不同步任何密码、私钥或 API 密钥"),
                    )
                    .child(
                        Button::new("sync-scopes-safe-default")
                            .ghost()
                            .h(px(26.))
                            .px(px(8.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reset_sync_editor_scopes(cx);
                            }))
                            .label("恢复安全默认"),
                    ),
            );

        for pair in SYNC_SCOPE_ITEMS.chunks(2) {
            form = form.child(
                h_flex()
                    .items_stretch()
                    .gap(px(8.))
                    .children(pair.iter().map(|(key, label, detail)| {
                        self.sync_scope_checkbox(editor, *key, label, detail, cx)
                    })),
            );
        }
        if editor.scopes.credentials {
            form = form.child(notice_banner(
                theme::danger(),
                IconName::KeyRound,
                "已启用敏感凭据同步：密码、私钥与 API 密钥会写入口令加密的同步载荷。请确认远端由你完全信任，并使用独立高强度同步口令。",
            ));
        }

        div()
            .id("sync-target-dialog")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .w(px(760.))
                    .max_h(px(820.))
                    .overflow_hidden()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(11.))
                            .px(px(18.))
                            .py(px(14.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(
                                if is_edit {
                                    IconName::CloudCog
                                } else {
                                    IconName::CloudUpload
                                },
                                theme::accent(),
                                36.,
                            ))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child(subtitle),
                                    ),
                            )
                            .child(
                                Button::new("sync-target-close")
                                    .ghost()
                                    .h(px(28.))
                                    .px(px(8.))
                                    .rounded(px(7.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_sync_target_editor(cx);
                                    }))
                                    .child(theme::icon(IconName::X, 14., theme::text_muted())),
                            ),
                    )
                    .child(form)
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .px(px(18.))
                            .py(px(12.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child(if is_edit {
                                        "同步口令与远端密钥留空时沿用已保存值；更改口令不会自动重新加密远端旧载荷。"
                                    } else {
                                        "同步口令至少 8 个字符；请与工作区密码和备份口令区分。"
                                    }),
                            )
                            .child(
                                Button::new("sync-target-cancel")
                                    .ghost()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_sync_target_editor(cx);
                                    }))
                                    .label("取消"),
                            )
                            .child(
                                Button::new("sync-target-submit")
                                    .primary()
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_sync_target_editor(cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_semibold()
                                            .text_color(theme::accent_ink())
                                            .child(if is_edit {
                                                "保存修改"
                                            } else {
                                                "创建同步目标"
                                            }),
                                    ),
                            ),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    fn sync_provider_chip(
        &self,
        editor: &SyncTargetEditor,
        kind: SyncProviderKind,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = editor.kind == kind;
        let button = if active {
            Button::new(id).secondary()
        } else {
            Button::new(id).ghost()
        };
        button
            .h(px(29.))
            .px(px(10.))
            .rounded(px(7.))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_sync_editor_kind(kind, cx);
            }))
            .label(kind.label())
            .into_any_element()
    }

    fn sync_mode_chip(
        &self,
        editor: &SyncTargetEditor,
        mode: SyncMode,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = editor.mode == mode;
        let button = if active {
            Button::new(id).secondary()
        } else {
            Button::new(id).ghost()
        };
        button
            .h(px(29.))
            .px(px(10.))
            .rounded(px(7.))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_sync_editor_mode(mode, cx);
            }))
            .label(mode.label())
            .into_any_element()
    }

    fn sync_flag_toggle(
        &self,
        editor: &SyncTargetEditor,
        flag: SyncFlag,
        id: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = match flag {
            SyncFlag::InsecureHttp => editor.allow_insecure_http,
            SyncFlag::PathStyle => editor.path_style,
            SyncFlag::Enabled => editor.enabled,
        };
        div()
            .id(id)
            .h(px(32.))
            .px(px(9.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(if active {
                theme::warning().opacity(0.45)
            } else {
                theme::hairline_soft()
            })
            .bg(if active {
                theme::warning().opacity(0.08)
            } else {
                theme::surface_inset()
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_sync_editor_flag(flag, cx);
            }))
            .child(
                div()
                    .size(px(15.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(if active {
                        theme::warning()
                    } else {
                        theme::hairline()
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(active, |this| {
                        this.child(theme::icon(IconName::Check, 10., theme::warning()))
                    }),
            )
            .child(
                div()
                    .text_size(px(10.))
                    .font_medium()
                    .text_color(if active {
                        theme::text_strong()
                    } else {
                        theme::text_muted()
                    })
                    .child(label),
            )
            .test_support()
            .into_any_element()
    }

    fn sync_scope_checkbox(
        &self,
        editor: &SyncTargetEditor,
        key: SyncScopeKey,
        label: &'static str,
        detail: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = sync_scope_value(&editor.scopes, key);
        let dangerous = key == SyncScopeKey::Credentials;
        let tone = if dangerous && active {
            theme::danger()
        } else if active {
            theme::accent()
        } else {
            theme::text_faint()
        };
        div()
            .id(format!("sync-scope-{}", key.id()))
            .flex_1()
            .min_w(px(0.))
            .p(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(if dangerous && active {
                theme::danger().opacity(0.42)
            } else if active {
                theme::accent().opacity(0.35)
            } else {
                theme::hairline_soft()
            })
            .bg(if dangerous && active {
                theme::danger().opacity(0.08)
            } else if active {
                theme::accent().opacity(0.07)
            } else {
                theme::surface_inset().opacity(0.55)
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_sync_editor_scope(key, cx);
            }))
            .child(
                div()
                    .size(px(16.))
                    .flex_shrink_0()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(tone)
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(active, |this| {
                        this.child(theme::icon(
                            IconName::Check,
                            10.,
                            if dangerous {
                                theme::danger()
                            } else {
                                theme::accent_bright()
                            },
                        ))
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(if active {
                                if dangerous {
                                    theme::danger()
                                } else {
                                    theme::text_strong()
                                }
                            } else {
                                theme::text_muted()
                            })
                            .child(label),
                    )
                    .child(
                        div()
                            .text_size(px(9.))
                            .text_color(theme::text_faint())
                            .child(detail),
                    ),
            )
            .test_support()
            .into_any_element()
    }
}

impl SyncScopeKey {
    const fn id(self) -> &'static str {
        match self {
            Self::Machines => "machines",
            Self::Settings => "settings",
            Self::Snippets => "snippets",
            Self::Notes => "notes",
            Self::Proxies => "proxies",
            Self::Forwards => "forwards",
            Self::KnownHosts => "known-hosts",
            Self::Ai => "ai",
            Self::Workspace => "workspace",
            Self::Credentials => "credentials",
        }
    }
}

fn sync_scope_value(scopes: &SyncScopes, key: SyncScopeKey) -> bool {
    match key {
        SyncScopeKey::Machines => scopes.machines,
        SyncScopeKey::Settings => scopes.settings,
        SyncScopeKey::Snippets => scopes.snippets,
        SyncScopeKey::Notes => scopes.notes,
        SyncScopeKey::Proxies => scopes.proxies,
        SyncScopeKey::Forwards => scopes.forwards,
        SyncScopeKey::KnownHosts => scopes.known_hosts,
        SyncScopeKey::Ai => scopes.ai,
        SyncScopeKey::Workspace => scopes.workspace,
        SyncScopeKey::Credentials => scopes.credentials,
    }
}

fn set_sync_scope(scopes: &mut SyncScopes, key: SyncScopeKey, value: bool) {
    match key {
        SyncScopeKey::Machines => scopes.machines = value,
        SyncScopeKey::Settings => scopes.settings = value,
        SyncScopeKey::Snippets => scopes.snippets = value,
        SyncScopeKey::Notes => scopes.notes = value,
        SyncScopeKey::Proxies => scopes.proxies = value,
        SyncScopeKey::Forwards => scopes.forwards = value,
        SyncScopeKey::KnownHosts => scopes.known_hosts = value,
        SyncScopeKey::Ai => scopes.ai = value,
        SyncScopeKey::Workspace => scopes.workspace = value,
        SyncScopeKey::Credentials => scopes.credentials = value,
    }
}

fn sync_scope_summary(scopes: &SyncScopes) -> String {
    let mut enabled = Vec::new();
    for (key, label, _) in SYNC_SCOPE_ITEMS {
        if key != SyncScopeKey::Credentials && sync_scope_value(scopes, key) {
            enabled.push(label.split('与').next().unwrap_or(label));
        }
    }
    let names = if enabled.len() <= 4 {
        enabled.join("、")
    } else {
        format!("{} 等 {} 项", enabled[..4].join("、"), enabled.len())
    };
    if scopes.credentials {
        format!("范围：{names} · 包含敏感凭据")
    } else if names.is_empty() {
        "范围：未选择任何集合 · 不含凭据".to_owned()
    } else {
        format!("范围：{names} · 不含凭据")
    }
}

fn sync_provider_summary(provider: &SyncProviderConfig) -> String {
    match provider {
        SyncProviderConfig::WebDav { endpoint, .. } => endpoint.clone(),
        SyncProviderConfig::GitHubGist {
            gist_id,
            filename,
            api_base,
            ..
        } => format!(
            "{api_base} · {filename}{}",
            gist_id
                .as_deref()
                .filter(|id| !id.trim().is_empty())
                .map(|id| format!(" · gist:{id}"))
                .unwrap_or_default()
        ),
        SyncProviderConfig::Gitea {
            endpoint,
            owner,
            repo,
            file_path,
            branch,
            ..
        } => format!("{endpoint} · {owner}/{repo} · {branch}:{file_path}"),
        SyncProviderConfig::GitLab {
            endpoint,
            project,
            file_path,
            branch,
            ..
        } => format!("{endpoint} · {project} · {branch}:{file_path}"),
        SyncProviderConfig::Gitee {
            endpoint,
            owner,
            repo,
            file_path,
            branch,
            ..
        } => format!("{endpoint} · {owner}/{repo} · {branch}:{file_path}"),
        SyncProviderConfig::Cnb {
            endpoint,
            project,
            file_path,
            branch,
            ..
        } => format!("{endpoint} · {project} · {branch}:{file_path}"),
        SyncProviderConfig::S3 {
            endpoint,
            bucket,
            key,
            region,
            ..
        } => format!("{endpoint} · {region}/{bucket}/{key}"),
    }
}

fn sync_target_from_editor(
    editor: &SyncTargetEditor,
    cx: &App,
) -> Result<SyncTargetConfig, String> {
    let name = sync_input_value(Some(&editor.name), cx);
    let name = name.trim().to_owned();
    if name.is_empty() {
        return Err("请输入同步目标名称".to_owned());
    }
    if name.chars().count() > 128 || name.chars().any(char::is_control) {
        return Err("同步目标名称必须是 1–128 个非控制字符".to_owned());
    }
    if editor.scopes.enabled_collections().is_empty() {
        return Err("至少选择一个同步范围".to_owned());
    }
    let interval_text = sync_input_value(Some(&editor.interval_minutes), cx);
    let interval_text = interval_text.trim();
    let interval_minutes = if interval_text.is_empty() || interval_text == "0" {
        None
    } else {
        Some(
            interval_text
                .parse::<u32>()
                .ok()
                .filter(|value| (5..=10_080).contains(value))
                .ok_or_else(|| "自动同步周期必须留空、0，或 5–10080 分钟之间的整数".to_owned())?,
        )
    };
    let timeout_text = sync_input_value(Some(&editor.timeout_secs), cx);
    let timeout_secs = timeout_text
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|value| (1..=300).contains(value))
        .ok_or_else(|| "连接超时必须是 1–300 秒的整数".to_owned())?;
    let passphrase_input = sync_input_value(Some(&editor.passphrase), cx);
    let passphrase_confirm = sync_input_value(Some(&editor.passphrase_confirm), cx);
    let existing = editor.existing.as_ref();
    let passphrase = if passphrase_input.is_empty() {
        if !passphrase_confirm.is_empty() {
            return Err("两次输入的同步口令不一致".to_owned());
        }
        let Some(existing) = existing else {
            return Err("同步口令必须在 8–128 个字符之间".to_owned());
        };
        if existing.passphrase.is_empty() {
            return Err("同步口令必须在 8–128 个字符之间".to_owned());
        }
        existing.passphrase.clone()
    } else {
        let length = passphrase_input.chars().count();
        if !(8..=128).contains(&length) || passphrase_input.chars().any(char::is_control) {
            return Err("同步口令必须在 8–128 个字符之间".to_owned());
        }
        if passphrase_input != passphrase_confirm {
            return Err("两次输入的同步口令不一致".to_owned());
        }
        passphrase_input
    };

    let provider = match editor.kind {
        SyncProviderKind::WebDav => {
            let endpoint = sync_input_value(Some(&editor.webdav_endpoint), cx);
            let endpoint = endpoint.trim().to_owned();
            validate_sync_url("WebDAV 地址", &endpoint, editor.allow_insecure_http)?;
            let username = sync_input_value(Some(&editor.webdav_username), cx);
            let username = username.trim();
            let username = (!username.is_empty()).then(|| username.to_owned());
            let password_input = sync_input_value(Some(&editor.webdav_password), cx);
            let existing_password = match existing.map(|target| &target.provider) {
                Some(SyncProviderConfig::WebDav { password, .. }) => password.clone(),
                _ => None,
            };
            let password = if password_input.is_empty() {
                username.as_ref().and(existing_password)
            } else {
                Some(password_input)
            };
            if username.is_some() != password.is_some() {
                return Err("WebDAV Basic Auth 需要同时填写用户名和密码".to_owned());
            }
            SyncProviderConfig::WebDav {
                endpoint,
                username,
                password,
                allow_insecure_http: editor.allow_insecure_http,
                timeout_secs,
            }
        }
        SyncProviderKind::GitHubGist => {
            let token_input = sync_input_value(Some(&editor.gist_token), cx);
            let existing_token = match existing.map(|target| &target.provider) {
                Some(SyncProviderConfig::GitHubGist { token, .. }) => Some(token.clone()),
                _ => None,
            };
            let token = if token_input.is_empty() {
                existing_token
            } else {
                Some(token_input)
            }
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "请输入 GitHub Token".to_owned())?;
            let gist_id = sync_input_value(Some(&editor.gist_id), cx);
            let gist_id = gist_id.trim();
            let gist_id = (!gist_id.is_empty()).then(|| gist_id.to_owned());
            let filename = sync_input_value(Some(&editor.gist_filename), cx);
            let filename = filename.trim().to_owned();
            if filename.is_empty() {
                return Err("请输入 Gist 文件名".to_owned());
            }
            let api_base = sync_input_value(Some(&editor.gist_api_base), cx);
            let api_base = api_base.trim().to_owned();
            validate_sync_url("GitHub API 地址", &api_base, editor.allow_insecure_http)?;
            SyncProviderConfig::GitHubGist {
                token,
                gist_id,
                filename,
                api_base,
                allow_insecure_http: editor.allow_insecure_http,
                timeout_secs,
            }
        }
        SyncProviderKind::Gitea => {
            let endpoint = sync_input_value(Some(&editor.gitea_endpoint), cx);
            let endpoint = endpoint.trim().to_owned();
            validate_sync_url("Gitea Endpoint", &endpoint, editor.allow_insecure_http)?;
            let token_input = sync_input_value(Some(&editor.gitea_token), cx);
            let existing_token = match existing.map(|target| &target.provider) {
                Some(SyncProviderConfig::Gitea { token, .. }) => Some(token.clone()),
                _ => None,
            };
            let token = if token_input.trim().is_empty() {
                existing_token
            } else {
                Some(token_input.trim().to_owned())
            }
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "请输入 Gitea Token".to_owned())?;
            let owner = sync_input_value(Some(&editor.gitea_owner), cx);
            let owner = owner.trim().to_owned();
            validate_sync_git_identifier("Gitea Owner", &owner)?;
            let repo = sync_input_value(Some(&editor.gitea_repo), cx);
            let repo = repo.trim().to_owned();
            validate_sync_git_identifier("Gitea Repository", &repo)?;
            let file_path = sync_input_value(Some(&editor.gitea_file), cx);
            let file_path = file_path.trim().to_owned();
            validate_sync_git_file_path("Gitea", &file_path)?;
            let branch = sync_input_value(Some(&editor.gitea_branch), cx);
            let branch = branch.trim().to_owned();
            validate_sync_git_branch(&branch)?;
            SyncProviderConfig::Gitea {
                endpoint,
                token,
                owner,
                repo,
                file_path,
                branch,
                allow_insecure_http: editor.allow_insecure_http,
                timeout_secs,
            }
        }
        SyncProviderKind::GitLab => {
            let endpoint = sync_input_value(Some(&editor.gitlab_endpoint), cx);
            let endpoint = endpoint.trim().to_owned();
            validate_sync_url("GitLab Endpoint", &endpoint, editor.allow_insecure_http)?;
            let token_input = sync_input_value(Some(&editor.gitlab_token), cx);
            let existing_token = match existing.map(|target| &target.provider) {
                Some(SyncProviderConfig::GitLab { token, .. }) => Some(token.clone()),
                _ => None,
            };
            let token = if token_input.trim().is_empty() {
                existing_token
            } else {
                Some(token_input.trim().to_owned())
            }
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "请输入 GitLab Token".to_owned())?;
            let project = sync_input_value(Some(&editor.gitlab_project), cx);
            let project = project.trim().to_owned();
            validate_sync_git_project(&project)?;
            let file_path = sync_input_value(Some(&editor.gitlab_file), cx);
            let file_path = file_path.trim().to_owned();
            validate_sync_git_file_path("GitLab", &file_path)?;
            let branch = sync_input_value(Some(&editor.gitlab_branch), cx);
            let branch = branch.trim().to_owned();
            validate_sync_git_branch(&branch)?;
            SyncProviderConfig::GitLab {
                endpoint,
                token,
                project,
                file_path,
                branch,
                allow_insecure_http: editor.allow_insecure_http,
                timeout_secs,
            }
        }
        SyncProviderKind::Gitee => {
            let endpoint = sync_input_value(Some(&editor.gitee_endpoint), cx);
            let endpoint = endpoint.trim().to_owned();
            validate_sync_url("Gitee Endpoint", &endpoint, editor.allow_insecure_http)?;
            let token_input = sync_input_value(Some(&editor.gitee_token), cx);
            let existing_token = match existing.map(|target| &target.provider) {
                Some(SyncProviderConfig::Gitee { token, .. }) => Some(token.clone()),
                _ => None,
            };
            let token = if token_input.trim().is_empty() {
                existing_token
            } else {
                Some(token_input.trim().to_owned())
            }
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "请输入 Gitee Token".to_owned())?;
            let owner = sync_input_value(Some(&editor.gitee_owner), cx);
            let owner = owner.trim().to_owned();
            validate_sync_git_identifier("Gitee Owner", &owner)?;
            let repo = sync_input_value(Some(&editor.gitee_repo), cx);
            let repo = repo.trim().to_owned();
            validate_sync_git_identifier("Gitee Repository", &repo)?;
            let file_path = sync_input_value(Some(&editor.gitee_file), cx);
            let file_path = file_path.trim().to_owned();
            validate_sync_git_file_path("Gitee", &file_path)?;
            let branch = sync_input_value(Some(&editor.gitee_branch), cx);
            let branch = branch.trim().to_owned();
            validate_sync_git_branch(&branch)?;
            SyncProviderConfig::Gitee {
                endpoint,
                token,
                owner,
                repo,
                file_path,
                branch,
                allow_insecure_http: editor.allow_insecure_http,
                timeout_secs,
            }
        }
        SyncProviderKind::Cnb => {
            let endpoint = sync_input_value(Some(&editor.cnb_endpoint), cx);
            let endpoint = endpoint.trim().to_owned();
            validate_sync_url("CNB Endpoint", &endpoint, editor.allow_insecure_http)?;
            let token_input = sync_input_value(Some(&editor.cnb_token), cx);
            let existing_token = match existing.map(|target| &target.provider) {
                Some(SyncProviderConfig::Cnb { token, .. }) => Some(token.clone()),
                _ => None,
            };
            let token = if token_input.trim().is_empty() {
                existing_token
            } else {
                Some(token_input.trim().to_owned())
            }
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "请输入 CNB Token".to_owned())?;
            let project = sync_input_value(Some(&editor.cnb_project), cx);
            let project = project.trim().to_owned();
            validate_sync_cnb_project(&project)?;
            let file_path = sync_input_value(Some(&editor.cnb_file), cx);
            let file_path = file_path.trim().to_owned();
            validate_sync_git_file_path("CNB", &file_path)?;
            let branch = sync_input_value(Some(&editor.cnb_branch), cx);
            let branch = branch.trim().to_owned();
            validate_sync_git_branch(&branch)?;
            SyncProviderConfig::Cnb {
                endpoint,
                token,
                project,
                file_path,
                branch,
                allow_insecure_http: editor.allow_insecure_http,
                timeout_secs,
            }
        }
        SyncProviderKind::S3 => {
            let endpoint = sync_input_value(Some(&editor.s3_endpoint), cx);
            let endpoint = endpoint.trim().to_owned();
            validate_sync_url("S3 Endpoint", &endpoint, editor.allow_insecure_http)?;
            let region = sync_input_value(Some(&editor.s3_region), cx);
            let region = region.trim().to_owned();
            let bucket = sync_input_value(Some(&editor.s3_bucket), cx);
            let bucket = bucket.trim().to_owned();
            let key = sync_input_value(Some(&editor.s3_key), cx);
            let key = key.trim().to_owned();
            if region.is_empty() || bucket.is_empty() || key.is_empty() {
                return Err("S3 Region、Bucket 与 Object Key 均不能为空".to_owned());
            }
            let access_input = sync_input_value(Some(&editor.s3_access_key), cx);
            let secret_input = sync_input_value(Some(&editor.s3_secret_key), cx);
            let (existing_access, existing_secret) = match existing.map(|target| &target.provider) {
                Some(SyncProviderConfig::S3 {
                    access_key,
                    secret_key,
                    ..
                }) => (Some(access_key.clone()), Some(secret_key.clone())),
                _ => (None, None),
            };
            let access_key = if access_input.trim().is_empty() {
                existing_access
            } else {
                Some(access_input)
            }
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "请输入 S3 Access Key".to_owned())?;
            let secret_key = if secret_input.is_empty() {
                existing_secret
            } else {
                Some(secret_input)
            }
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "请输入 S3 Secret Key".to_owned())?;
            SyncProviderConfig::S3 {
                endpoint,
                region,
                bucket,
                key,
                access_key,
                secret_key,
                path_style: editor.path_style,
                allow_insecure_http: editor.allow_insecure_http,
                timeout_secs,
            }
        }
    };

    Ok(SyncTargetConfig {
        id: existing.map(|target| target.id.clone()).unwrap_or_default(),
        name,
        provider,
        passphrase,
        mode: editor.mode,
        scopes: editor.scopes.clone(),
        enabled: editor.enabled,
        interval_minutes,
        last_synced_at: existing.and_then(|target| target.last_synced_at),
        last_result: existing.and_then(|target| target.last_result.clone()),
        last_conflicts: existing.and_then(|target| target.last_conflicts),
        last_conflict_details: existing
            .map(|target| target.last_conflict_details.clone())
            .unwrap_or_default(),
    })
}

fn validate_sync_url(label: &str, value: &str, allow_insecure_http: bool) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!("请输入 {label}"));
    }
    if value.chars().any(char::is_whitespace) {
        return Err(format!("{label}不能包含空白字符"));
    }
    let lower = value.to_ascii_lowercase();
    let rest = if let Some(rest) = lower.strip_prefix("https://") {
        rest
    } else if let Some(rest) = lower.strip_prefix("http://") {
        if !allow_insecure_http {
            return Err(format!(
                "{label}仅允许 HTTPS；确需明文 HTTP 时请先开启“允许明文 HTTP”"
            ));
        }
        rest
    } else {
        return Err(format!("{label}必须以 https:// 开头"));
    };
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty() {
        return Err(format!("{label}缺少主机名"));
    }
    if authority.contains('@') {
        return Err(format!("{label}不能内嵌用户名或密码"));
    }
    if value.contains(['?', '#']) {
        return Err(format!("{label}不能包含查询参数或片段"));
    }
    Ok(())
}

fn validate_sync_git_identifier(label: &str, value: &str) -> Result<(), String> {
    let valid = !value.is_empty()
        && value.len() <= 100
        && value != "."
        && value != ".."
        && !value
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
        && !value.contains(['/', '\\']);
    if !valid {
        return Err(format!(
            "{label} 必须是 1–100 字节、不含空白、斜杠、反斜杠或 . / .. 的名称"
        ));
    }
    Ok(())
}

fn validate_sync_git_project(value: &str) -> Result<(), String> {
    let valid = !value.is_empty()
        && value.len() <= 512
        && !value.starts_with('/')
        && !value.ends_with('/')
        && !value.contains("//")
        && !value.contains('\\')
        && !value
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
        && !value
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..");
    if !valid {
        return Err(
            "GitLab 项目必须是路径 group/subgroup/project 或数字 ID，不能含空白、空段、. / .. 或反斜杠"
                .to_owned(),
        );
    }
    Ok(())
}

fn validate_sync_cnb_project(value: &str) -> Result<(), String> {
    let valid = !value.is_empty()
        && value.len() <= 512
        && !value.starts_with('/')
        && !value.ends_with('/')
        && !value.contains("//")
        && !value.contains('\\')
        && !value
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
        && value.split('/').count() >= 2
        && !value
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..");
    if !valid {
        return Err(
            "CNB 仓库路径必须是 group/repository（可含多级分组），不能含空白、空段、. / .. 或反斜杠"
                .to_owned(),
        );
    }
    Ok(())
}

fn validate_sync_git_file_path(provider: &str, value: &str) -> Result<(), String> {
    let valid = !value.is_empty()
        && value.len() <= 1_024
        && !value.starts_with('/')
        && !value.ends_with('/')
        && !value.contains("//")
        && !value.contains('\\')
        && !value.chars().any(char::is_control)
        && !value
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..");
    if !valid {
        return Err(format!(
            "{provider} 同步文件路径必须是不超过 1024 字节的仓库内相对路径，不能是绝对路径或包含 ..、空段、反斜杠或控制字符"
        ));
    }
    Ok(())
}

fn validate_sync_git_branch(branch: &str) -> Result<(), String> {
    let valid = !branch.is_empty()
        && branch.len() <= 255
        && branch != "@"
        && !branch.starts_with('/')
        && !branch.ends_with('/')
        && !branch.ends_with('.')
        && !branch.contains("//")
        && !branch.contains("..")
        && !branch.contains("@{")
        && !branch.starts_with('.')
        && !branch.chars().any(|character| {
            character.is_control()
                || character.is_whitespace()
                || matches!(character, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
        })
        && !branch.split('/').any(|segment| {
            segment.is_empty()
                || segment.starts_with('.')
                || segment.ends_with('.')
                || segment.ends_with(".lock")
        });
    if !valid {
        return Err(
            "分支必须是有效 Git 引用名，不能为空、含空白或控制字符、..，也不能以 / 开头或结尾"
                .to_owned(),
        );
    }
    Ok(())
}

fn unique_preview_target_id(targets: &[SyncTargetConfig]) -> String {
    let base = format!("sync-preview-{}", preview_now_ms());
    let mut candidate = base.clone();
    let mut suffix = 1_u32;
    while targets.iter().any(|target| target.id == candidate) {
        candidate = format!("{base}-{suffix}");
        suffix = suffix.saturating_add(1);
    }
    candidate
}

fn sync_input_value(input: Option<&Entity<InputState>>, cx: &App) -> String {
    input
        .map(|input| input.read(cx).value().to_string())
        .unwrap_or_default()
}

fn set_sync_input(
    input: &Entity<InputState>,
    value: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    input.update(cx, |state, cx| {
        state.set_value(value.unwrap_or_default(), window, cx);
    });
}

fn sync_form_field(label: &'static str, child: impl IntoElement) -> AnyElement {
    super::dialogs::form_field(label, child)
}

fn sync_format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GiB", bytes as f64 / GIB)
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn sync_relative_delay(delay_ms: i64) -> String {
    let minutes = delay_ms.max(0).saturating_add(59_999) / 60_000;
    if minutes < 1 {
        "不到 1 分钟后".to_owned()
    } else if minutes < 60 {
        format!("{minutes} 分钟后")
    } else if minutes < 24 * 60 {
        format!("{} 小时 {} 分钟后", minutes / 60, minutes % 60)
    } else {
        format!("{} 天后", minutes / (24 * 60))
    }
}

fn preview_prune_plan(
    backups: &[ManagedBackupFile],
    policy: BackupRetentionPolicy,
    now_ms: i64,
) -> Vec<String> {
    if backups.len() <= 1 {
        return Vec::new();
    }
    let age_limit_ms = i64::from(policy.max_age_days)
        .saturating_mul(24)
        .saturating_mul(60)
        .saturating_mul(60)
        .saturating_mul(1_000);
    let mut retained_bytes = 0_u64;
    let mut remove = Vec::new();
    for (index, backup) in backups.iter().enumerate() {
        if index == 0 {
            retained_bytes = backup.size_bytes;
            continue;
        }
        let expired = now_ms.saturating_sub(backup.modified_ms) > age_limit_ms;
        let over_count = index >= policy.max_count;
        let over_capacity =
            retained_bytes.saturating_add(backup.size_bytes) > policy.max_total_bytes;
        if expired || over_count || over_capacity {
            remove.push(backup.name.clone());
        } else {
            retained_bytes = retained_bytes.saturating_add(backup.size_bytes);
        }
    }
    remove
}

fn preview_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod automation_tests {
    use std::fs;

    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;
    use orbit_runtime::{NativeRuntime, RuntimePaths, SyncProviderConfig};

    use super::super::OrbitShell;
    use super::{SyncConflictWinner, SyncMode, SyncScopes, SyncTargetConfig, preview_now_ms};

    fn runtime_periodic_target() -> SyncTargetConfig {
        SyncTargetConfig {
            id: "runtime-periodic-target".to_owned(),
            name: "Runtime Periodic Target".to_owned(),
            provider: SyncProviderConfig::WebDav {
                endpoint: "https://dav.example.invalid/workspace.json".to_owned(),
                username: None,
                password: None,
                allow_insecure_http: false,
                timeout_secs: 15,
            },
            passphrase: "runtime-scheduler-passphrase".to_owned(),
            mode: SyncMode::Bidirectional,
            scopes: SyncScopes::safe_default(),
            enabled: true,
            interval_minutes: Some(60),
            last_synced_at: None,
            last_result: None,
            last_conflicts: None,
            last_conflict_details: Vec::new(),
        }
    }

    fn run_ui_test(name: &'static str, test: fn(&mut TestAppContext)) {
        gpui_kit::run_test_once(
            0,
            Box::new(move |dispatcher| {
                let mut context = TestAppContext::build(dispatcher.clone(), Some(name));
                let _entity_refcounts = context.app.borrow().ref_counts_drop_handle();
                test(&mut context);
                context.run_until_parked();
                context.update(|cx| {
                    cx.background_executor().forbid_parking();
                    cx.quit();
                });
                context.run_until_parked();
                drop(context);
                dispatcher.drain_tasks();
                drop(dispatcher);
            }),
        );
    }

    #[test]
    fn preview_interval_editor_validates_and_persists_without_network() {
        run_ui_test(
            "preview_interval_editor_validates_and_persists_without_network",
            |cx| {
                cx.update(gpui_kit::init);
                let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

                cx.update(|window, app| {
                    window.render_frame(app);
                    window.click("nav-sync", app);
                    window.render_frame(app);
                    assert_eq!(
                        view.read(app).sync_workbench.targets[0].interval_minutes,
                        Some(60)
                    );
                    assert!(view.read(app).sync_workbench.timer_task.is_none());
                    assert!(
                        window
                            .try_find("sync-target-schedule-sync-preview-webdav")
                            .is_some()
                    );

                    window.click("sync-target-edit-sync-preview-webdav", app);
                    window.render_frame(app);
                    assert_eq!(
                        view.read(app)
                            .sync_workbench
                            .editor
                            .as_ref()
                            .expect("editor")
                            .interval_minutes
                            .read(app)
                            .value(),
                        "60"
                    );
                    view.update(app, |shell, cx| {
                        let editor = shell.sync_workbench.editor.as_ref().expect("editor");
                        editor.interval_minutes.update(cx, |state, cx| {
                            state.set_value("4", window, cx);
                        });
                    });
                    window.click("sync-target-submit", app);
                    window.render_frame(app);
                    assert!(
                        view.read(app)
                            .sync_workbench
                            .editor
                            .as_ref()
                            .and_then(|editor| editor.error.as_deref())
                            .is_some_and(|error| error.contains("5–10080"))
                    );
                    assert_eq!(
                        view.read(app).sync_workbench.targets[0].interval_minutes,
                        Some(60)
                    );

                    view.update(app, |shell, cx| {
                        let editor = shell.sync_workbench.editor.as_ref().expect("editor");
                        editor.interval_minutes.update(cx, |state, cx| {
                            state.set_value("0", window, cx);
                        });
                    });
                    window.click("sync-target-submit", app);
                    window.render_frame(app);
                    assert!(view.read(app).sync_workbench.editor.is_none());
                    assert_eq!(
                        view.read(app).sync_workbench.targets[0].interval_minutes,
                        None
                    );
                    assert_eq!(
                        view.read(app)
                            .sync_workbench
                            .scheduler
                            .target_status("sync-preview-webdav")
                            .and_then(|status| status.next_run_at_ms),
                        None
                    );

                    window.click("sync-target-edit-sync-preview-webdav", app);
                    window.render_frame(app);
                    view.update(app, |shell, cx| {
                        let editor = shell.sync_workbench.editor.as_ref().expect("editor");
                        editor.interval_minutes.update(cx, |state, cx| {
                            state.set_value("15", window, cx);
                        });
                    });
                    window.click("sync-target-submit", app);
                    window.render_frame(app);
                    let workbench = &view.read(app).sync_workbench;
                    assert_eq!(workbench.targets[0].interval_minutes, Some(15));
                    assert!(workbench.timer_task.is_none());
                    assert!(
                        workbench
                            .scheduler
                            .target_status("sync-preview-webdav")
                            .and_then(|status| status.next_run_at_ms)
                            .is_some()
                    );
                    assert!(
                        workbench
                            .notice
                            .as_deref()
                            .is_some_and(|notice| notice.contains("预览模式"))
                    );
                });
            },
        );
    }

    #[test]
    fn preview_conflict_count_expands_sanitized_summaries() {
        run_ui_test("preview_conflict_count_expands_sanitized_summaries", |cx| {
            cx.update(gpui_kit::init);
            let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

            cx.update(|window, app| {
                window.render_frame(app);
                window.click("nav-sync", app);
                window.render_frame(app);
                assert!(
                    window
                        .try_find("sync-conflicts-sync-preview-webdav")
                        .is_some()
                );
                assert!(
                    window
                        .try_find("sync-conflict-list-sync-preview-webdav")
                        .is_none()
                );
                assert!(
                    window
                        .try_find("sync-conflicts-sync-preview-gist")
                        .is_none()
                );

                window.click("sync-conflicts-sync-preview-webdav", app);
                window.render_frame(app);
                assert!(
                    window
                        .try_find("sync-conflict-list-sync-preview-webdav")
                        .is_some()
                );
                assert!(
                    window
                        .try_find("sync-conflict-row-sync-preview-webdav-0")
                        .is_some()
                );
                let details = &view.read(app).sync_workbench.targets[0].last_conflict_details;
                assert_eq!(details.len(), 1);
                assert_eq!(details[0].collection(), "machines");
                assert_eq!(details[0].record_id(), "preview-node-prod-01");
                assert_eq!(details[0].winner, SyncConflictWinner::Local);
                let serialized = serde_json::to_string(details).expect("summary json");
                assert!(!serialized.contains("preview-webdav-password"));
                assert!(!serialized.contains("preview-sync-passphrase"));

                window.click("sync-target-run-sync-preview-webdav", app);
                window.render_frame(app);
                assert_eq!(
                    view.read(app).sync_workbench.targets[0]
                        .last_conflict_details
                        .len(),
                    1
                );
                window.click("sync-conflicts-sync-preview-webdav", app);
                window.render_frame(app);
                assert!(
                    window
                        .try_find("sync-conflict-list-sync-preview-webdav")
                        .is_none()
                );
            });
        });
    }

    #[test]
    fn preview_backup_rows_show_validation_and_verify_locally() {
        run_ui_test(
            "preview_backup_rows_show_validation_and_verify_locally",
            |cx| {
                cx.update(gpui_kit::init);
                let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

                cx.update(|window, app| {
                    window.render_frame(app);
                    window.click("nav-sync", app);
                    window.render_frame(app);
                    assert!(window.try_find("managed-backup-validation-0").is_some());
                    assert!(window.try_find("managed-backup-validation-2").is_some());
                    assert!(
                        window
                            .try_find("managed-backup-validation-reason-2")
                            .is_some()
                    );
                    assert!(
                        view.read(app).sync_workbench.backups[0]
                            .validation
                            .is_valid()
                    );
                    assert!(
                        view.read(app).sync_workbench.backups[2]
                            .validation
                            .failure_reason()
                            .is_some_and(|reason| reason.contains("校验失败"))
                    );

                    window.click("managed-backup-verify-2", app);
                    window.render_frame(app);
                    {
                        let shell = view.read(app);
                        assert_eq!(shell.sync_workbench.backups.len(), 3);
                        assert!(
                            shell
                                .sync_workbench
                                .error
                                .as_deref()
                                .is_some_and(|error| error.contains("校验失败"))
                        );
                        assert!(
                            shell
                                .sync_workbench
                                .notice
                                .as_deref()
                                .is_none_or(|notice| !notice.contains("完整性校验通过"))
                        );
                    }
                    window.click("managed-backup-verify-0", app);
                    window.render_frame(app);
                    {
                        let shell = view.read(app);
                        assert!(shell.sync_workbench.error.is_none());
                        assert!(
                            shell
                                .sync_workbench
                                .notice
                                .as_deref()
                                .is_some_and(|notice| {
                                    notice.contains("预览模式")
                                        && notice.contains("完整性校验通过")
                                        && notice.contains("未读取磁盘")
                                })
                        );
                    }
                });
            },
        );
    }

    #[test]
    fn real_runtime_starts_periodic_scheduler_after_entering_sync() {
        run_ui_test(
            "real_runtime_starts_periodic_scheduler_after_entering_sync",
            |cx| {
                cx.update(gpui_kit::init);
                let temp = tempfile::tempdir().expect("tempdir");
                let runtime =
                    NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
                runtime
                    .save_sync_target_blocking(runtime_periodic_target())
                    .expect("save periodic target");
                let handle = runtime.clone();
                let (view, cx) =
                    cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

                cx.update(|window, app| {
                    window.render_frame(app);
                    window.click("nav-sync", app);
                    window.render_frame(app);
                    let before = preview_now_ms();
                    let shell = view.read(app);
                    assert!(!shell.sync_workbench.preview);
                    assert!(shell.sync_workbench.timer_task.is_some());
                    let status = shell
                        .sync_workbench
                        .scheduler
                        .target_status("runtime-periodic-target")
                        .expect("periodic status");
                    assert!(!status.running);
                    assert!(status.next_run_at_ms.is_some_and(|at| at > before));
                    let debug = format!("{:?}", shell.sync_workbench.scheduler);
                    assert!(!debug.contains("runtime-scheduler-passphrase"));
                    assert!(
                        window
                            .try_find("sync-target-schedule-runtime-periodic-target")
                            .is_some()
                    );

                    window.click("sync-target-edit-runtime-periodic-target", app);
                    window.render_frame(app);
                    view.update(app, |shell, cx| {
                        let editor = shell.sync_workbench.editor.as_ref().expect("editor");
                        editor.interval_minutes.update(cx, |state, cx| {
                            state.set_value("0", window, cx);
                        });
                    });
                    window.click("sync-target-submit", app);
                    window.render_frame(app);
                    assert_eq!(
                        handle.list_sync_targets_blocking().expect("targets")[0].interval_minutes,
                        None
                    );
                    assert_eq!(
                        view.read(app)
                            .sync_workbench
                            .scheduler
                            .target_status("runtime-periodic-target")
                            .and_then(|status| status.next_run_at_ms),
                        None
                    );
                });
            },
        );
    }

    #[test]
    fn real_corrupt_managed_backup_is_listed_reported_and_deletable() {
        run_ui_test(
            "real_corrupt_managed_backup_is_listed_reported_and_deletable",
            |cx| {
                cx.update(gpui_kit::init);
                let temp = tempfile::tempdir().expect("tempdir");
                let backups = temp.path().join("backups");
                fs::create_dir_all(&backups).expect("backup dir");
                fs::write(backups.join("corrupt.orbitbackup"), b"{truncated")
                    .expect("write corrupt backup");
                let runtime =
                    NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
                let (view, cx) =
                    cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

                cx.update(|window, app| {
                    window.render_frame(app);
                    window.click("nav-sync", app);
                    window.render_frame(app);
                    assert_eq!(view.read(app).sync_workbench.backups.len(), 1);
                    assert!(window.try_find("managed-backup-validation-0").is_some());
                    assert!(
                        window
                            .try_find("managed-backup-validation-reason-0")
                            .is_some()
                    );
                    assert!(
                        !view.read(app).sync_workbench.backups[0]
                            .validation
                            .is_valid()
                    );

                    window.click("managed-backup-verify-0", app);
                    window.render_frame(app);
                    assert!(
                        view.read(app)
                            .sync_workbench
                            .error
                            .as_deref()
                            .is_some_and(|error| error.contains("校验失败"))
                    );

                    window.click("managed-backup-delete-0", app);
                    window.render_frame(app);
                    window.click("managed-backup-delete-confirm", app);
                    window.render_frame(app);
                    assert!(view.read(app).sync_workbench.backups.is_empty());
                    assert!(!backups.join("corrupt.orbitbackup").exists());
                });
            },
        );
    }
}

#[cfg(test)]
mod git_provider_tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;
    use orbit_runtime::{SyncMode, SyncProviderConfig, SyncProviderKind};

    use super::super::OrbitShell;
    use super::SyncConnectionState;

    #[gpui_kit::test]
    fn preview_git_provider_examples_test_and_simulate_sync(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-sync", app);
            window.render_frame(app);

            let targets = &view.read(app).sync_workbench.targets;
            assert!(targets.len() >= 5);
            let gitea = targets
                .iter()
                .find(|target| target.id == "sync-preview-gitea")
                .expect("gitea example");
            assert_eq!(gitea.provider_kind(), SyncProviderKind::Gitea);
            let gitlab = targets
                .iter()
                .find(|target| target.id == "sync-preview-gitlab")
                .expect("gitlab example");
            assert_eq!(gitlab.provider_kind(), SyncProviderKind::GitLab);
            let gitee = targets
                .iter()
                .find(|target| target.id == "sync-preview-gitee")
                .expect("gitee example");
            assert_eq!(gitee.provider_kind(), SyncProviderKind::Gitee);
            let cnb = targets
                .iter()
                .find(|target| target.id == "sync-preview-cnb")
                .expect("cnb example");
            assert_eq!(cnb.provider_kind(), SyncProviderKind::Cnb);
            assert!(!format!("{gitea:?}").contains("preview-gitea-token"));
            assert!(!format!("{gitlab:?}").contains("preview-gitlab-token"));
            assert!(!format!("{gitee:?}").contains("preview-gitee-token"));
            assert!(!format!("{cnb:?}").contains("preview-cnb-token"));
            assert!(window.try_find("sync-target-sync-preview-gitea").is_some());
            assert!(window.try_find("sync-target-sync-preview-gitlab").is_some());
            assert!(window.try_find("sync-target-sync-preview-gitee").is_some());
            assert!(window.try_find("sync-target-sync-preview-cnb").is_some());

            view.update(app, |shell, cx| {
                shell.test_sync_target("sync-preview-gitea".to_owned(), cx);
            });
            window.render_frame(app);
            assert!(matches!(
                view.read(app)
                    .sync_workbench
                    .connection_states
                    .get("sync-preview-gitea"),
                Some(SyncConnectionState::Connected(message)) if message.contains("预览模拟")
            ));

            view.update(app, |shell, cx| {
                shell.run_sync_target("sync-preview-gitea".to_owned(), cx);
            });
            window.render_frame(app);
            let gitea = view
                .read(app)
                .sync_workbench
                .targets
                .iter()
                .find(|target| target.id == "sync-preview-gitea")
                .cloned()
                .expect("gitea example");
            assert_eq!(gitea.last_conflicts, Some(0));
            assert!(
                gitea
                    .last_result
                    .as_deref()
                    .is_some_and(|result| result.contains("双向完成"))
            );

            view.update(app, |shell, cx| {
                shell.run_sync_target("sync-preview-gitlab".to_owned(), cx);
            });
            window.render_frame(app);
            let gitlab = view
                .read(app)
                .sync_workbench
                .targets
                .iter()
                .find(|target| target.id == "sync-preview-gitlab")
                .cloned()
                .expect("gitlab example");
            assert!(
                gitlab
                    .last_result
                    .as_deref()
                    .is_some_and(|result| result.contains("上传完成"))
            );

            view.update(app, |shell, cx| {
                shell.test_sync_target("sync-preview-gitee".to_owned(), cx);
            });
            window.render_frame(app);
            assert!(matches!(
                view.read(app)
                    .sync_workbench
                    .connection_states
                    .get("sync-preview-gitee"),
                Some(SyncConnectionState::Connected(message)) if message.contains("预览模拟")
            ));
            view.update(app, |shell, cx| {
                shell.run_sync_target("sync-preview-cnb".to_owned(), cx);
            });
            window.render_frame(app);
            let cnb = view
                .read(app)
                .sync_workbench
                .targets
                .iter()
                .find(|target| target.id == "sync-preview-cnb")
                .cloned()
                .expect("cnb example");
            assert!(
                cnb.last_result
                    .as_deref()
                    .is_some_and(|result| result.contains("双向完成"))
            );
            assert!(view.read(app).sync_workbench.error.is_none());
            assert!(
                view.read(app)
                    .sync_workbench
                    .notice
                    .as_deref()
                    .is_some_and(
                        |notice| notice.contains("预览模式") && notice.contains("未访问远端")
                    )
            );
        });
    }

    #[gpui_kit::test]
    fn preview_gitea_editor_validates_creates_and_preserves_secret_on_edit(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-sync", app);
            window.render_frame(app);
            window.click("sync-target-new", app);
            window.render_frame(app);
            window.click("sync-provider-gitea", app);
            window.render_frame(app);

            for anchor in [
                "sync-gitea-endpoint",
                "sync-gitea-token",
                "sync-gitea-owner",
                "sync-gitea-repo",
                "sync-gitea-file",
                "sync-gitea-branch",
                "sync-provider-timeout",
                "sync-provider-insecure",
            ] {
                assert!(window.try_find(anchor).is_some(), "missing {anchor}");
            }
            {
                let shell = view.read(app);
                let editor = shell.sync_workbench.editor.as_ref().expect("editor");
                assert_eq!(editor.kind, SyncProviderKind::Gitea);
                assert_eq!(
                    editor.gitea_file.read(app).value(),
                    "sync/orbitdesk-sync.json"
                );
                assert_eq!(editor.gitea_branch.read(app).value(), "main");
            }
            view.update(app, |shell, cx| {
                let editor = shell.sync_workbench.editor.as_ref().expect("editor");
                editor
                    .name
                    .update(cx, |state, cx| state.set_value("自建 Gitea", window, cx));
                editor.gitea_endpoint.update(cx, |state, cx| {
                    state.set_value("http://gitea.internal:3000", window, cx)
                });
                editor.gitea_token.update(cx, |state, cx| {
                    state.set_value("gitea-ui-secret-token", window, cx)
                });
                editor
                    .gitea_owner
                    .update(cx, |state, cx| state.set_value("ops-team", window, cx));
                editor
                    .gitea_repo
                    .update(cx, |state, cx| state.set_value("orbit-sync", window, cx));
                editor.gitea_file.update(cx, |state, cx| {
                    state.set_value("sync/state.json", window, cx)
                });
                editor
                    .passphrase
                    .update(cx, |state, cx| state.set_value("sync-pass-123", window, cx));
                editor
                    .passphrase_confirm
                    .update(cx, |state, cx| state.set_value("sync-pass-123", window, cx));
            });

            window.click("sync-target-submit", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .sync_workbench
                    .editor
                    .as_ref()
                    .and_then(|editor| editor.error.as_deref())
                    .is_some_and(|error| error.contains("HTTPS"))
            );

            window.click("sync-provider-insecure", app);
            window.render_frame(app);
            view.update(app, |shell, cx| {
                let editor = shell.sync_workbench.editor.as_ref().expect("editor");
                editor.gitea_file.update(cx, |state, cx| {
                    state.set_value("../escape.json", window, cx)
                });
            });
            window.click("sync-target-submit", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .sync_workbench
                    .editor
                    .as_ref()
                    .and_then(|editor| editor.error.as_deref())
                    .is_some_and(|error| error.contains("相对路径"))
            );

            view.update(app, |shell, cx| {
                let editor = shell.sync_workbench.editor.as_ref().expect("editor");
                editor.gitea_file.update(cx, |state, cx| {
                    state.set_value("sync/state.json", window, cx)
                });
                editor.gitea_branch.update(cx, |state, cx| {
                    state.set_value("feature..broken", window, cx)
                });
            });
            window.click("sync-target-submit", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .sync_workbench
                    .editor
                    .as_ref()
                    .and_then(|editor| editor.error.as_deref())
                    .is_some_and(|error| error.contains("Git 引用名"))
            );

            view.update(app, |shell, cx| {
                let editor = shell.sync_workbench.editor.as_ref().expect("editor");
                editor
                    .gitea_branch
                    .update(cx, |state, cx| state.set_value("feature/sync", window, cx));
            });
            window.click("sync-target-submit", app);
            window.render_frame(app);
            assert!(view.read(app).sync_workbench.editor.is_none());
            let created = view
                .read(app)
                .sync_workbench
                .targets
                .iter()
                .find(|target| target.name == "自建 Gitea")
                .cloned()
                .expect("created gitea target");
            match &created.provider {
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
                    assert_eq!(endpoint, "http://gitea.internal:3000");
                    assert_eq!(token, "gitea-ui-secret-token");
                    assert_eq!(owner, "ops-team");
                    assert_eq!(repo, "orbit-sync");
                    assert_eq!(file_path, "sync/state.json");
                    assert_eq!(branch, "feature/sync");
                    assert!(*allow_insecure_http);
                    assert_eq!(*timeout_secs, 30);
                }
                other => panic!("unexpected provider: {other:?}"),
            }

            assert!(
                window
                    .try_find(format!("sync-target-edit-{}", created.id))
                    .is_some()
            );
            view.update(app, |shell, cx| {
                shell.open_sync_target_editor(Some(&created), window, cx);
            });
            window.render_frame(app);
            {
                let shell = view.read(app);
                let editor = shell.sync_workbench.editor.as_ref().expect("edit");
                assert_eq!(editor.kind, SyncProviderKind::Gitea);
                assert_eq!(
                    editor.gitea_endpoint.read(app).value(),
                    "http://gitea.internal:3000"
                );
                assert_eq!(editor.gitea_token.read(app).value(), "");
                assert_eq!(editor.gitea_owner.read(app).value(), "ops-team");
                assert_eq!(editor.gitea_branch.read(app).value(), "feature/sync");
            }
            view.update(app, |shell, cx| {
                let editor = shell.sync_workbench.editor.as_ref().expect("edit");
                editor
                    .gitea_owner
                    .update(cx, |state, cx| state.set_value("platform-team", window, cx));
                editor
                    .gitea_branch
                    .update(cx, |state, cx| state.set_value("release/v1", window, cx));
            });
            window.click("sync-target-submit", app);
            window.render_frame(app);
            let updated = view
                .read(app)
                .sync_workbench
                .targets
                .iter()
                .find(|target| target.id == created.id)
                .cloned()
                .expect("updated gitea target");
            match updated.provider {
                SyncProviderConfig::Gitea {
                    owner,
                    branch,
                    token,
                    ..
                } => {
                    assert_eq!(owner, "platform-team");
                    assert_eq!(branch, "release/v1");
                    assert_eq!(token, "gitea-ui-secret-token");
                }
                other => panic!("unexpected provider: {other:?}"),
            }
        });
    }

    #[gpui_kit::test]
    fn preview_gitlab_editor_validates_creates_and_updates_existing_target(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-sync", app);
            window.render_frame(app);
            window.click("sync-target-edit-sync-preview-gitlab", app);
            window.render_frame(app);
            for anchor in [
                "sync-gitlab-endpoint",
                "sync-gitlab-token",
                "sync-gitlab-project",
                "sync-gitlab-file",
                "sync-gitlab-branch",
                "sync-provider-timeout",
                "sync-provider-insecure",
            ] {
                assert!(window.try_find(anchor).is_some(), "missing {anchor}");
            }
            {
                let shell = view.read(app);
                let editor = shell.sync_workbench.editor.as_ref().expect("edit");
                assert_eq!(editor.kind, SyncProviderKind::GitLab);
                assert_eq!(
                    editor.gitlab_endpoint.read(app).value(),
                    "https://gitlab.example.com"
                );
                assert_eq!(
                    editor.gitlab_project.read(app).value(),
                    "platform/orbitdesk"
                );
                assert_eq!(editor.gitlab_file.read(app).value(), "state/sync.json");
                assert_eq!(editor.gitlab_branch.read(app).value(), "sync/stable");
                assert_eq!(editor.gitlab_token.read(app).value(), "");
            }

            view.update(app, |shell, cx| {
                let editor = shell.sync_workbench.editor.as_ref().expect("edit");
                editor.gitlab_project.update(cx, |state, cx| {
                    state.set_value("platform/../escaping", window, cx)
                });
            });
            window.click("sync-target-submit", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .sync_workbench
                    .editor
                    .as_ref()
                    .and_then(|editor| editor.error.as_deref())
                    .is_some_and(|error| error.contains("GitLab 项目"))
            );
            let unchanged = view
                .read(app)
                .sync_workbench
                .targets
                .iter()
                .find(|target| target.id == "sync-preview-gitlab")
                .cloned()
                .expect("gitlab target");
            assert!(matches!(
                unchanged.provider,
                SyncProviderConfig::GitLab { ref project, .. }
                    if project == "platform/orbitdesk"
            ));

            view.update(app, |shell, cx| {
                let editor = shell.sync_workbench.editor.as_ref().expect("edit");
                editor.gitlab_project.update(cx, |state, cx| {
                    state.set_value("platform/orbitdesk", window, cx)
                });
                editor.gitlab_file.update(cx, |state, cx| {
                    state.set_value("state/sync-next.json", window, cx)
                });
                editor
                    .gitlab_branch
                    .update(cx, |state, cx| state.set_value("sync/stable-2", window, cx));
            });
            window.click("sync-target-submit", app);
            window.render_frame(app);
            assert!(view.read(app).sync_workbench.editor.is_none());
            let updated = view
                .read(app)
                .sync_workbench
                .targets
                .iter()
                .find(|target| target.id == "sync-preview-gitlab")
                .cloned()
                .expect("updated gitlab target");
            match updated.provider {
                SyncProviderConfig::GitLab {
                    token,
                    file_path,
                    branch,
                    ..
                } => {
                    assert_eq!(token, "preview-gitlab-token");
                    assert_eq!(file_path, "state/sync-next.json");
                    assert_eq!(branch, "sync/stable-2");
                }
                other => panic!("unexpected provider: {other:?}"),
            }
            assert_eq!(updated.mode, SyncMode::PushOnly);

            window.click("sync-target-run-sync-preview-gitlab", app);
            window.render_frame(app);
            let synced = view
                .read(app)
                .sync_workbench
                .targets
                .iter()
                .find(|target| target.id == "sync-preview-gitlab")
                .cloned()
                .expect("synced gitlab target");
            assert!(
                synced
                    .last_result
                    .as_deref()
                    .is_some_and(|result| result.contains("上传完成"))
            );
            assert!(matches!(
                view.read(app)
                    .sync_workbench
                    .connection_states
                    .get("sync-preview-gitlab"),
                Some(SyncConnectionState::Connected(message)) if message.contains("预览模拟")
            ));

            window.click("sync-target-new", app);
            window.render_frame(app);
            window.click("sync-provider-gitlab", app);
            window.render_frame(app);
            view.update(app, |shell, cx| {
                let editor = shell.sync_workbench.editor.as_ref().expect("new");
                editor
                    .name
                    .update(cx, |state, cx| state.set_value("新建 GitLab", window, cx));
                editor.gitlab_endpoint.update(cx, |state, cx| {
                    state.set_value("https://gitlab.internal", window, cx)
                });
                editor.gitlab_token.update(cx, |state, cx| {
                    state.set_value("gitlab-ui-secret-token", window, cx)
                });
                editor.gitlab_project.update(cx, |state, cx| {
                    state.set_value("group/sub/project", window, cx)
                });
                editor
                    .gitlab_file
                    .update(cx, |state, cx| state.set_value("sync/lab.json", window, cx));
                editor
                    .gitlab_branch
                    .update(cx, |state, cx| state.set_value("main", window, cx));
                editor
                    .passphrase
                    .update(cx, |state, cx| state.set_value("sync-pass-123", window, cx));
                editor
                    .passphrase_confirm
                    .update(cx, |state, cx| state.set_value("sync-pass-123", window, cx));
            });
            window.click("sync-target-submit", app);
            window.render_frame(app);
            assert!(view.read(app).sync_workbench.editor.is_none());
            let created = view
                .read(app)
                .sync_workbench
                .targets
                .iter()
                .find(|target| target.name == "新建 GitLab")
                .cloned()
                .expect("created gitlab target");
            match created.provider {
                SyncProviderConfig::GitLab {
                    endpoint,
                    token,
                    project,
                    file_path,
                    branch,
                    ..
                } => {
                    assert_eq!(endpoint, "https://gitlab.internal");
                    assert_eq!(token, "gitlab-ui-secret-token");
                    assert_eq!(project, "group/sub/project");
                    assert_eq!(file_path, "sync/lab.json");
                    assert_eq!(branch, "main");
                }
                other => panic!("unexpected provider: {other:?}"),
            }
        });
    }

    #[gpui_kit::test]
    fn preview_gitee_and_cnb_editors_validate_create_and_preserve_tokens(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-sync", app);
            window.render_frame(app);
            window.click("sync-target-new", app);
            window.render_frame(app);
            window.click("sync-provider-gitee", app);
            window.render_frame(app);

            for anchor in [
                "sync-gitee-endpoint",
                "sync-gitee-token",
                "sync-gitee-owner",
                "sync-gitee-repo",
                "sync-gitee-file",
                "sync-gitee-branch",
                "sync-provider-timeout",
                "sync-provider-insecure",
            ] {
                assert!(window.try_find(anchor).is_some(), "missing {anchor}");
            }
            view.update(app, |shell, cx| {
                let editor = shell.sync_workbench.editor.as_ref().expect("gitee editor");
                assert_eq!(editor.kind, SyncProviderKind::Gitee);
                editor
                    .name
                    .update(cx, |state, cx| state.set_value("Gitee 同步", window, cx));
                editor.gitee_endpoint.update(cx, |state, cx| {
                    state.set_value("http://gitee.internal", window, cx)
                });
                editor.gitee_token.update(cx, |state, cx| {
                    state.set_value("gitee-ui-secret-token", window, cx)
                });
                editor
                    .gitee_owner
                    .update(cx, |state, cx| state.set_value("ops-team", window, cx));
                editor
                    .gitee_repo
                    .update(cx, |state, cx| state.set_value("orbit-sync", window, cx));
                editor
                    .passphrase
                    .update(cx, |state, cx| state.set_value("sync-pass-123", window, cx));
                editor
                    .passphrase_confirm
                    .update(cx, |state, cx| state.set_value("sync-pass-123", window, cx));
            });
            window.click("sync-target-submit", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .sync_workbench
                    .editor
                    .as_ref()
                    .and_then(|editor| editor.error.as_deref())
                    .is_some_and(|error| error.contains("HTTPS"))
            );

            window.click("sync-provider-insecure", app);
            window.render_frame(app);
            view.update(app, |shell, cx| {
                let editor = shell.sync_workbench.editor.as_ref().expect("gitee editor");
                editor.gitee_file.update(cx, |state, cx| {
                    state.set_value("../escape.json", window, cx)
                });
            });
            window.click("sync-target-submit", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .sync_workbench
                    .editor
                    .as_ref()
                    .and_then(|editor| editor.error.as_deref())
                    .is_some_and(|error| error.contains("相对路径"))
            );

            view.update(app, |shell, cx| {
                let editor = shell.sync_workbench.editor.as_ref().expect("gitee editor");
                editor.gitee_file.update(cx, |state, cx| {
                    state.set_value("sync/state.json", window, cx)
                });
                editor
                    .gitee_branch
                    .update(cx, |state, cx| state.set_value("feature/sync", window, cx));
            });
            window.click("sync-target-submit", app);
            window.render_frame(app);
            assert!(view.read(app).sync_workbench.editor.is_none());
            let created = view
                .read(app)
                .sync_workbench
                .targets
                .iter()
                .find(|target| target.name == "Gitee 同步")
                .cloned()
                .expect("created gitee target");
            match &created.provider {
                SyncProviderConfig::Gitee {
                    endpoint,
                    token,
                    owner,
                    repo,
                    file_path,
                    branch,
                    allow_insecure_http,
                    ..
                } => {
                    assert_eq!(endpoint, "http://gitee.internal");
                    assert_eq!(token, "gitee-ui-secret-token");
                    assert_eq!(owner, "ops-team");
                    assert_eq!(repo, "orbit-sync");
                    assert_eq!(file_path, "sync/state.json");
                    assert_eq!(branch, "feature/sync");
                    assert!(*allow_insecure_http);
                }
                other => panic!("unexpected provider: {other:?}"),
            }

            view.update(app, |shell, cx| {
                shell.open_sync_target_editor(Some(&created), window, cx);
            });
            window.render_frame(app);
            {
                let shell = view.read(app);
                let editor = shell.sync_workbench.editor.as_ref().expect("gitee edit");
                assert_eq!(editor.gitee_token.read(app).value(), "");
                assert_eq!(
                    editor.gitee_endpoint.read(app).value(),
                    "http://gitee.internal"
                );
            }
            view.update(app, |shell, cx| {
                let editor = shell.sync_workbench.editor.as_ref().expect("gitee edit");
                editor
                    .gitee_owner
                    .update(cx, |state, cx| state.set_value("platform", window, cx));
            });
            window.click("sync-target-submit", app);
            window.render_frame(app);
            let updated = view
                .read(app)
                .sync_workbench
                .targets
                .iter()
                .find(|target| target.id == created.id)
                .cloned()
                .expect("updated gitee target");
            assert!(matches!(
                updated.provider,
                SyncProviderConfig::Gitee {
                    ref owner,
                    ref token,
                    ..
                } if owner == "platform" && token == "gitee-ui-secret-token"
            ));

            window.click("sync-target-new", app);
            window.render_frame(app);
            window.click("sync-provider-cnb", app);
            window.render_frame(app);
            for anchor in [
                "sync-cnb-endpoint",
                "sync-cnb-token",
                "sync-cnb-project",
                "sync-cnb-file",
                "sync-cnb-branch",
                "sync-provider-timeout",
                "sync-provider-insecure",
            ] {
                assert!(window.try_find(anchor).is_some(), "missing {anchor}");
            }
            assert_eq!(
                view.read(app)
                    .sync_workbench
                    .editor
                    .as_ref()
                    .expect("cnb editor")
                    .cnb_file
                    .read(app)
                    .value(),
                "sync/orbitdesk-sync.json"
            );
            view.update(app, |shell, cx| {
                let editor = shell.sync_workbench.editor.as_ref().expect("cnb editor");
                assert_eq!(editor.kind, SyncProviderKind::Cnb);
                editor
                    .name
                    .update(cx, |state, cx| state.set_value("CNB 同步", window, cx));
                editor.cnb_endpoint.update(cx, |state, cx| {
                    state.set_value("https://cnb.cool", window, cx)
                });
                editor.cnb_token.update(cx, |state, cx| {
                    state.set_value("cnb-ui-secret-token", window, cx)
                });
                editor
                    .cnb_project
                    .update(cx, |state, cx| state.set_value("single", window, cx));
                editor
                    .passphrase
                    .update(cx, |state, cx| state.set_value("sync-pass-123", window, cx));
                editor
                    .passphrase_confirm
                    .update(cx, |state, cx| state.set_value("sync-pass-123", window, cx));
            });
            window.click("sync-target-submit", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .sync_workbench
                    .editor
                    .as_ref()
                    .and_then(|editor| editor.error.as_deref())
                    .is_some_and(|error| error.contains("CNB 仓库路径"))
            );

            view.update(app, |shell, cx| {
                let editor = shell.sync_workbench.editor.as_ref().expect("cnb editor");
                editor.cnb_project.update(cx, |state, cx| {
                    state.set_value("team/orbitdesk", window, cx)
                });
                editor
                    .cnb_file
                    .update(cx, |state, cx| state.set_value("sync/cnb.json", window, cx));
            });
            window.click("sync-target-submit", app);
            window.render_frame(app);
            assert!(view.read(app).sync_workbench.editor.is_none());
            let created = view
                .read(app)
                .sync_workbench
                .targets
                .iter()
                .find(|target| target.name == "CNB 同步")
                .cloned()
                .expect("created cnb target");
            match &created.provider {
                SyncProviderConfig::Cnb {
                    endpoint,
                    token,
                    project,
                    file_path,
                    branch,
                    ..
                } => {
                    assert_eq!(endpoint, "https://cnb.cool");
                    assert_eq!(token, "cnb-ui-secret-token");
                    assert_eq!(project, "team/orbitdesk");
                    assert_eq!(file_path, "sync/cnb.json");
                    assert_eq!(branch, "main");
                }
                other => panic!("unexpected provider: {other:?}"),
            }
            assert!(format!("{created:?}").contains("[REDACTED]"));
            assert!(!format!("{created:?}").contains("cnb-ui-secret-token"));
        });
    }
}

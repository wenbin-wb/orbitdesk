//! 原生工作区加密备份与恢复对话框。

use std::path::PathBuf;

use orbit_runtime::{ManagedBackupFile, NativeBackupExport, NativeBackupRestore};

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BackupDialogMode {
    Export,
    Restore,
    ManagedCreate,
    ManagedRestore,
}

impl BackupDialogMode {
    const fn is_managed(self) -> bool {
        matches!(self, Self::ManagedCreate | Self::ManagedRestore)
    }

    const fn needs_confirmation(self) -> bool {
        matches!(self, Self::Export | Self::ManagedCreate)
    }

    const fn id_prefix(self) -> &'static str {
        if self.is_managed() {
            "managed-backup"
        } else {
            "backup"
        }
    }

    const fn submit_label(self) -> &'static str {
        match self {
            Self::Export => "导出加密备份",
            Self::Restore => "恢复加密备份",
            Self::ManagedCreate => "创建托管备份",
            Self::ManagedRestore => "恢复托管备份",
        }
    }
}

pub(super) struct BackupDialog {
    pub(super) mode: BackupDialogMode,
    pub(super) managed_name: Option<String>,
    pub(super) preview: bool,
    pub(super) path: Entity<InputState>,
    pub(super) password: Entity<InputState>,
    pub(super) confirm: Entity<InputState>,
    pub(super) error: Option<String>,
    pub(super) status: Option<String>,
    pub(super) busy: bool,
}

enum BackupTaskResult {
    Export(Result<NativeBackupExport, RuntimeError>),
    Restore(Result<NativeBackupRestore, RuntimeError>),
    ManagedCreate(Result<ManagedBackupFile, RuntimeError>),
    ManagedRestore(Result<NativeBackupRestore, RuntimeError>),
}

impl OrbitShell {
    pub(super) fn open_backup_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_backup_dialog(BackupDialogMode::Export, None, window, cx);
    }

    pub(super) fn open_backup_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_backup_dialog(BackupDialogMode::Restore, None, window, cx);
    }

    pub(super) fn open_managed_backup_create(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_backup_dialog(BackupDialogMode::ManagedCreate, None, window, cx);
    }

    pub(super) fn open_managed_backup_restore(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_backup_dialog(BackupDialogMode::ManagedRestore, Some(name), window, cx);
    }

    fn open_backup_dialog(
        &mut self,
        mode: BackupDialogMode,
        managed_name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let preview = self.sync_workbench.preview;
        if !self.is_runtime_open() && !(mode.is_managed() && preview) {
            self.model.activity = "只有已解锁的本地工作区可以使用加密备份".to_owned();
            cx.notify();
            return;
        }
        self.command_palette = None;
        self.node_editor = None;
        self.delete_confirm = None;
        self.forward_dialog = None;
        self.sync_workbench.editor = None;
        let path = cx.new(|cx| {
            InputState::new(window, cx).placeholder(match mode {
                BackupDialogMode::Export => "备份文件保存路径，例如 ~/orbitdesk-backup.orbitbackup",
                BackupDialogMode::Restore => "选择或输入已有加密备份文件路径",
                BackupDialogMode::ManagedCreate | BackupDialogMode::ManagedRestore => {
                    "托管备份由 OrbitDesk 自动管理"
                }
            })
        });
        if mode == BackupDialogMode::Export {
            let default_path = std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("orbitdesk-backup.orbitbackup");
            path.update(cx, |state, cx| {
                state.set_value(default_path.to_string_lossy().into_owned(), window, cx);
            });
        }
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("备份口令（8–128 个字符）")
        });
        let confirm = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("再次输入备份口令")
        });
        password.update(cx, |state, cx| state.focus(window, cx));
        self.backup_dialog = Some(BackupDialog {
            mode,
            managed_name,
            preview: mode.is_managed() && preview,
            path,
            password,
            confirm,
            error: None,
            status: None,
            busy: false,
        });
        cx.notify();
    }

    pub(super) fn close_backup_dialog(&mut self, cx: &mut Context<Self>) {
        if self
            .backup_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.busy)
        {
            return;
        }
        self.backup_dialog = None;
        cx.notify();
    }

    pub(super) fn pick_backup_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.backup_dialog.as_ref() else {
            return;
        };
        if dialog.busy {
            return;
        }
        match dialog.mode {
            BackupDialogMode::Export => {
                let directory = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let receiver =
                    cx.prompt_for_new_path(&directory, Some("orbitdesk-backup.orbitbackup"));
                cx.spawn_in(window, async move |this, cx| {
                    let Ok(Ok(Some(path))) = receiver.await else {
                        return;
                    };
                    let _ = cx.update(|window, app| {
                        let _ = this.update(app, |shell, cx| {
                            if let Some(dialog) = shell.backup_dialog.as_ref() {
                                dialog.path.update(cx, |state, cx| {
                                    state.set_value(
                                        path.to_string_lossy().into_owned(),
                                        window,
                                        cx,
                                    );
                                });
                            }
                            cx.notify();
                        });
                    });
                })
                .detach();
            }
            BackupDialogMode::Restore => {
                let receiver = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("选择 OrbitDesk 加密备份".into()),
                });
                cx.spawn_in(window, async move |this, cx| {
                    let Ok(Ok(Some(mut paths))) = receiver.await else {
                        return;
                    };
                    let Some(path) = paths.pop() else {
                        return;
                    };
                    let _ = cx.update(|window, app| {
                        let _ = this.update(app, |shell, cx| {
                            if let Some(dialog) = shell.backup_dialog.as_ref() {
                                dialog.path.update(cx, |state, cx| {
                                    state.set_value(
                                        path.to_string_lossy().into_owned(),
                                        window,
                                        cx,
                                    );
                                });
                            }
                            cx.notify();
                        });
                    });
                })
                .detach();
            }
            BackupDialogMode::ManagedCreate | BackupDialogMode::ManagedRestore => {}
        }
    }

    pub(super) fn submit_backup_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.backup_dialog.as_ref() else {
            return;
        };
        if dialog.busy {
            return;
        }
        let mode = dialog.mode;
        let preview = dialog.preview;
        let managed_name = dialog.managed_name.clone();
        let path = dialog.path.read(cx).value().trim().to_owned();
        let password = dialog.password.read(cx).value().to_string();
        let confirmation = dialog.confirm.read(cx).value().to_string();
        let error = if !mode.is_managed() && path.is_empty() {
            Some("请输入备份文件路径".to_owned())
        } else if !(8..=128).contains(&password.encode_utf16().count()) {
            Some("备份口令长度需为 8–128 个字符".to_owned())
        } else if mode.needs_confirmation() && password != confirmation {
            Some("两次输入的备份口令不一致".to_owned())
        } else if mode == BackupDialogMode::ManagedRestore
            && managed_name.as_deref().is_none_or(str::is_empty)
        {
            Some("未选择要恢复的托管备份".to_owned())
        } else {
            None
        };
        if let Some(error) = error {
            if let Some(dialog) = self.backup_dialog.as_mut() {
                dialog.error = Some(error);
                dialog.status = None;
            }
            cx.notify();
            return;
        }

        if preview && mode.is_managed() {
            match mode {
                BackupDialogMode::ManagedCreate => {
                    let backup = self.preview_create_managed_backup();
                    let message = format!(
                        "已创建托管加密备份 · 预览模式（仅内存） · {} · {}",
                        backup.name,
                        format_size(backup.size_bytes)
                    );
                    if let Some(dialog) = self.backup_dialog.as_mut() {
                        dialog.busy = false;
                        dialog.error = None;
                        dialog.status = Some(message.clone());
                    }
                    self.sync_workbench.notice = Some(message.clone());
                    self.model.activity = message;
                }
                BackupDialogMode::ManagedRestore => {
                    let name = managed_name.unwrap_or_default();
                    if self.preview_restore_managed_backup(&name) {
                        self.backup_dialog = None;
                    } else if let Some(dialog) = self.backup_dialog.as_mut() {
                        dialog.error = self.sync_workbench.error.clone();
                        dialog.status = None;
                    }
                }
                BackupDialogMode::Export | BackupDialogMode::Restore => {}
            }
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let path = PathBuf::from(path);
        let activity = match mode {
            BackupDialogMode::Export => format!("正在导出加密备份到 {}…", path.display()),
            BackupDialogMode::Restore => format!("正在从 {} 恢复加密备份…", path.display()),
            BackupDialogMode::ManagedCreate => "正在创建托管加密备份…".to_owned(),
            BackupDialogMode::ManagedRestore => format!(
                "正在从托管备份 {} 恢复工作区…",
                managed_name.as_deref().unwrap_or("")
            ),
        };
        if let Some(dialog) = self.backup_dialog.as_mut() {
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some(activity.clone());
        }
        self.model.activity = activity;
        cx.notify();

        let task = cx.background_executor().spawn(async move {
            match mode {
                BackupDialogMode::Export => BackupTaskResult::Export(
                    runtime.export_native_backup_blocking(&password, &path),
                ),
                BackupDialogMode::Restore => BackupTaskResult::Restore(
                    runtime.restore_native_backup_blocking(&password, &path),
                ),
                BackupDialogMode::ManagedCreate => BackupTaskResult::ManagedCreate(
                    runtime.create_managed_backup_blocking(&password),
                ),
                BackupDialogMode::ManagedRestore => {
                    BackupTaskResult::ManagedRestore(runtime.restore_managed_backup_blocking(
                        managed_name.as_deref().unwrap_or_default(),
                        &password,
                    ))
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|window, app| {
                let _ = this.update(app, |this, cx| {
                    this.finish_backup(result, window, cx);
                });
            });
        })
        .detach();
    }

    fn finish_backup(
        &mut self,
        result: BackupTaskResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            BackupTaskResult::Export(Ok(exported)) => {
                let message = format!(
                    "已导出加密备份 · {} · {}",
                    exported.path.display(),
                    format_size(exported.bytes)
                );
                if let Some(dialog) = self.backup_dialog.as_mut() {
                    dialog.busy = false;
                    dialog.error = None;
                    dialog.status = Some(message.clone());
                }
                self.model.activity = message;
            }
            BackupTaskResult::Export(Err(error)) => {
                self.finish_backup_error("导出加密备份失败", &error, cx);
                return;
            }
            BackupTaskResult::Restore(Ok(restored)) => {
                self.finish_workspace_restore(restored, "已恢复加密备份".to_owned(), window, cx);
            }
            BackupTaskResult::Restore(Err(error)) => {
                self.finish_backup_error("恢复加密备份失败", &error, cx);
                return;
            }
            BackupTaskResult::ManagedCreate(Ok(backup)) => {
                let message = format!(
                    "已创建托管加密备份 · {} · {}",
                    backup.name,
                    format_size(backup.size_bytes)
                );
                if let Some(runtime) = self.runtime_for_restore() {
                    self.sync_workbench.reload_from_runtime(&runtime);
                }
                self.sync_workbench.error = None;
                self.sync_workbench.notice = Some(message.clone());
                if let Some(dialog) = self.backup_dialog.as_mut() {
                    dialog.busy = false;
                    dialog.error = None;
                    dialog.status = Some(message.clone());
                }
                self.model.activity = message;
            }
            BackupTaskResult::ManagedCreate(Err(error)) => {
                self.finish_backup_error("创建托管加密备份失败", &error, cx);
                return;
            }
            BackupTaskResult::ManagedRestore(Ok(restored)) => {
                let name = self
                    .backup_dialog
                    .as_ref()
                    .and_then(|dialog| dialog.managed_name.clone())
                    .unwrap_or_else(|| "托管备份".to_owned());
                self.finish_workspace_restore(
                    restored,
                    format!("已恢复托管备份 {name}"),
                    window,
                    cx,
                );
            }
            BackupTaskResult::ManagedRestore(Err(error)) => {
                self.finish_backup_error("恢复托管备份失败", &error, cx);
                return;
            }
        }
        cx.notify();
    }

    fn finish_workspace_restore(
        &mut self,
        restored: NativeBackupRestore,
        prefix: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.backup_dialog = None;
        self.close_all_terminal_tabs();
        self.cleanup_terminal_triggers();
        self.pending_host_key = None;
        self.host_key_error = None;
        self.file_browser = None;
        self.file_editor = None;
        self.hex_viewer = None;
        self.system_state = None;
        self.system_action = None;
        self.command_palette = None;
        self.node_editor = None;
        self.delete_confirm = None;
        self.forward_dialog = None;
        self.log_tab = None;
        self.log_status = None;
        self.snippet_editing = None;
        self.snippet_confirm_run = None;
        self.snippet_confirm_delete = None;
        self.known_host_reset_confirm = None;
        let runtime = self.runtime_for_restore();
        let active_section = self.model.active_section;
        let message = format!(
            "{prefix} · 恢复前快照：{}",
            restored.recovery_path.display()
        );
        if restored.status.is_locked() {
            let Some(runtime) = runtime else {
                return;
            };
            let password_input = cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder("输入工作区密码")
            });
            password_input.update(cx, |state, cx| state.focus(window, cx));
            self.model = empty_locked_model();
            self.binding = RuntimeBinding::Locked { runtime };
            self.password_input = Some(password_input);
            self.unlock_error = None;
            self.snippets = Vec::new();
            self.next_snippet_id = 1;
            self.sync_workbench = SyncWorkbench::empty(false);
            self.model.activity = format!("{message} · 请使用原工作区密码解锁");
        } else if let Some(runtime) = runtime {
            self.snippets = load_snippets(&runtime);
            self.next_snippet_id = next_snippet_id(&self.snippets);
            self.sidebar_collapsed = super::shell::load_sidebar_collapsed(&runtime);
            if let Ok(settings) = runtime.settings_blocking() {
                self.system_auto_refresh = settings.auto_refresh_enabled();
                if let Some(size) = settings
                    .extra
                    .get("ui.terminalFontSize")
                    .and_then(serde_json::Value::as_f64)
                {
                    self.terminal_font_size = (size as f32).clamp(9.0, 20.0);
                }
            }
            if self.system_auto_refresh {
                self.start_system_auto_refresh(cx);
            }
            self.model = model_from_runtime(&runtime);
            self.model.active_section = active_section;
            self.sync_workbench = SyncWorkbench::from_runtime(&runtime);
            self.binding = RuntimeBinding::Open { runtime };
            self.password_input = None;
            self.unlock_error = None;
            self.model.activity = message;
        }
    }

    fn finish_backup_error(&mut self, action: &str, error: &RuntimeError, cx: &mut Context<Self>) {
        let message = format!("{action} ({}): {error}", error.code());
        if let Some(dialog) = self.backup_dialog.as_mut() {
            dialog.busy = false;
            dialog.error = Some(message.clone());
            dialog.status = None;
        }
        self.model.activity = message;
        cx.notify();
    }

    fn runtime_for_restore(&self) -> Option<NativeRuntime> {
        match &self.binding {
            RuntimeBinding::Open { runtime } | RuntimeBinding::Locked { runtime } => {
                Some(runtime.clone())
            }
            RuntimeBinding::Demo | RuntimeBinding::Failed { .. } => None,
        }
    }

    fn close_all_terminal_tabs(&mut self) {
        for mut tab in self.terminal_tabs.drain(..) {
            tab.close_sessions();
        }
        self.terminal_layout.split_tabs.clear();
        self.terminal_layout.recordings.clear();
        self.terminal_layout.ime = super::terminal::TerminalImeState::default();
        self.terminal_layout.image_cache.borrow_mut().clear();
        self.terminal_layout.replay = None;
        self.terminal_layout.last_cast_path = None;
        self.active_terminal = None;
    }

    pub(super) fn backup_dialog_overlay(
        &self,
        dialog: &BackupDialog,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mode = dialog.mode;
        let is_managed = mode.is_managed();
        let is_restore = matches!(
            mode,
            BackupDialogMode::Restore | BackupDialogMode::ManagedRestore
        );
        let id_prefix = mode.id_prefix();
        let title = match mode {
            BackupDialogMode::Export => "导出加密备份",
            BackupDialogMode::Restore => "恢复加密备份",
            BackupDialogMode::ManagedCreate => "创建托管加密备份",
            BackupDialogMode::ManagedRestore => "恢复托管备份",
        };
        let subtitle = match mode {
            BackupDialogMode::Export => {
                "生成 SQLite 一致性快照，并用独立口令加密数据库、密钥文件与 known_hosts。"
            }
            BackupDialogMode::Restore => {
                "解密并验证备份后替换当前工作区；恢复前会自动保存快照，失败时回滚。"
            }
            BackupDialogMode::ManagedCreate => {
                "生成工作区一致性快照并保存到托管备份目录，使用独立口令加密。"
            }
            BackupDialogMode::ManagedRestore => {
                "解密并验证托管备份后替换当前工作区；恢复前自动保存快照，失败时回滚。"
            }
        };
        let warning = match mode {
            BackupDialogMode::Export | BackupDialogMode::ManagedCreate => {
                "备份口令用于 AES-256-GCM 与 scrypt 加密。忘记口令将无法恢复备份。"
            }
            BackupDialogMode::Restore | BackupDialogMode::ManagedRestore => {
                "恢复会关闭当前终端和远程工作台，并替换本地工作区。受保护的工作区恢复后需要原工作区密码解锁。"
            }
        };

        div()
            .id(format!("{id_prefix}-dialog"))
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .w(px(620.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .px(px(18.))
                            .py(px(16.))
                            .gap(px(11.))
                            .items_center()
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(
                                if !is_restore {
                                    IconName::ShieldCheck
                                } else {
                                    IconName::RefreshCw
                                },
                                theme::accent(),
                                36.,
                            ))
                            .child(
                                v_flex()
                                    .flex_1()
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
                                Button::new(format!("{id_prefix}-close"))
                                    .ghost()
                                    .h(px(28.))
                                    .px(px(8.))
                                    .rounded(px(7.))
                                    .disabled(dialog.busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_backup_dialog(cx);
                                    }))
                                    .child(theme::icon(IconName::X, 14., theme::text_muted())),
                            ),
                    )
                    .child(
                        v_flex()
                            .p(px(18.))
                            .gap(px(12.))
                            .child(notice_banner(
                                theme::warning(),
                                IconName::CircleAlert,
                                warning,
                            ))
                            .when(dialog.preview, |this| {
                                this.child(
                                    div()
                                        .id("managed-backup-preview")
                                        .w_full()
                                        .child(notice_banner(
                                            theme::warning(),
                                            IconName::Info,
                                            "预览模式：仅验证口令并模拟托管备份操作，不会写入磁盘或替换工作区。",
                                        ))
                                        .test_support(),
                                )
                            })
                            .when(!is_managed, |this| {
                                this.child(
                                v_flex()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_medium()
                                            .text_color(theme::text_muted())
                                            .child("备份文件路径"),
                                    )
                                    .child(
                                        h_flex()
                                            .gap(px(8.))
                                            .items_center()
                                            .child(
                                                Input::new(&dialog.path)
                                                    .id(format!("{id_prefix}-path"))
                                                    .w_full(),
                                            )
                                            .child(
                                                Button::new(format!("{id_prefix}-pick-path"))
                                                    .outline()
                                                    .h(px(30.))
                                                    .px(px(10.))
                                                    .rounded(px(7.))
                                                    .disabled(dialog.busy)
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.pick_backup_path(window, cx)
                                                    }))
                                                    .child("选择"),
                                            ),
                                    ),
                                )
                            })
                            .when(is_managed && is_restore, |this| {
                                this.child(
                                    v_flex()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_medium()
                                                .text_color(theme::text_muted())
                                                .child("将恢复的托管备份"),
                                        )
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(8.))
                                                .p(px(9.))
                                                .rounded(px(8.))
                                                .border_1()
                                                .border_color(theme::hairline_soft())
                                                .bg(theme::surface_inset())
                                                .child(theme::icon(
                                                    IconName::Archive,
                                                    14.,
                                                    theme::violet(),
                                                ))
                                                .child(
                                                    div()
                                                        .id("managed-backup-selected-name")
                                                        .flex_1()
                                                        .min_w(px(0.))
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_ellipsis()
                                                        .font_family(
                                                            cx.theme().mono_font_family.clone(),
                                                        )
                                                        .text_size(px(10.5))
                                                        .text_color(theme::text_body())
                                                        .child(
                                                            dialog
                                                                .managed_name
                                                                .clone()
                                                                .unwrap_or_default(),
                                                        )
                                                        .test_support(),
                                                ),
                                        ),
                                )
                            })
                            .child(
                                v_flex()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_medium()
                                            .text_color(theme::text_muted())
                                            .child("备份口令"),
                                    )
                                    .child(
                                        Input::new(&dialog.password)
                                            .id(format!("{id_prefix}-password"))
                                            .w_full(),
                                    ),
                            )
                            .when(mode.needs_confirmation(), |this| {
                                this.child(
                                    v_flex()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_medium()
                                                .text_color(theme::text_muted())
                                                .child("确认备份口令"),
                                        )
                                        .child(
                                            Input::new(&dialog.confirm)
                                                .id(format!("{id_prefix}-confirm"))
                                                .w_full(),
                                        ),
                                )
                            })
                            .when_some(dialog.status.clone(), |this, status| {
                                this.child(
                                    div()
                                        .id(format!("{id_prefix}-status"))
                                        .w_full()
                                        .child(notice_banner(
                                            theme::success(),
                                            IconName::ShieldCheck,
                                            status,
                                        ))
                                        .test_support(),
                                )
                            })
                            .when_some(dialog.error.clone(), |this, error| {
                                this.child(
                                    div()
                                        .id(format!("{id_prefix}-error"))
                                        .w_full()
                                        .child(notice_banner(
                                            theme::danger(),
                                            IconName::CircleAlert,
                                            error,
                                        ))
                                        .test_support(),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .px(px(18.))
                            .py(px(12.))
                            .justify_end()
                            .gap(px(8.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                Button::new(format!("{id_prefix}-cancel"))
                                    .ghost()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .disabled(dialog.busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_backup_dialog(cx);
                                    }))
                                    .label("取消"),
                            )
                            .child(
                                Button::new(format!("{id_prefix}-submit"))
                                    .primary()
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .disabled(dialog.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_backup_dialog(window, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_semibold()
                                            .text_color(theme::accent_ink())
                                            .child(if dialog.busy {
                                                "处理中…"
                                            } else {
                                                mode.submit_label()
                                            }),
                                    ),
                            ),
                    ),
            )
            .test_support()
            .into_any_element()
    }
}

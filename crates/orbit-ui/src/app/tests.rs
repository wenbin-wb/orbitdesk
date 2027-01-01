use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::{
    AuthMethodChoice, FileAction, FileBrowser, FileClipboardMode, FileSort, LiveTerminal,
    OrbitShell, SystemState, TerminalSelection, TerminalStatus, UploadProgress, UploadTask,
    UploadTaskStatus, terminal_bytes_for_keystroke,
};
use crate::model::{AppSection, BrowserAction};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Keystroke, Modifiers, ScrollDelta, point};
use orbit_domain::{AuthMethod, MachineInput, MachineStatus, MachineStatusReport, SecretString};
use orbit_runtime::{
    ContainerInfo, FileRevision, HexPreview, LineEnding, LocalUploadFile, NativeRuntime,
    RuntimePaths, RuntimeStatus, SftpEntry, SystemInventory, TextEncoding,
};
use orbit_storage::Storage;
use orbit_storage::VaultEnvelope;
use orbit_storage::vault::{hash_password_scrypt, read_key_file};
use orbit_terminal::{TerminalConfig, TerminalEmulator, TerminalSize};
use tokio_util::sync::CancellationToken;

#[gpui_kit::test]
fn native_shell_renders_and_drives_node_and_browser_state(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("nav-terminal").is_some());
        assert!(window.try_find("node-gpu-lab-03").is_some());

        window.click("node-gpu-lab-03", app);
        window.render_frame(app);
        assert_eq!(view.read(app).model.selected_node, Some(2));

        window.click("open-intranet", app);
        window.render_frame(app);
        assert!(view.read(app).model.last_browser_action.is_none());

        window.click("toggle-status", app);
        window.render_frame(app);
        assert!(view.read(app).model.selected().unwrap().is_online());

        window.click("open-intranet", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app).model.last_browser_action,
            Some(BrowserAction::Ready {
                node_id: "gpu-lab-03".into(),
                endpoint: "researcher@10.0.36.41:22".into(),
            })
        );

        window.click("nav-terminal", app);
        window.render_frame(app);
        assert_eq!(view.read(app).model.active_section, AppSection::Terminal);
        assert!(window.try_find("back-to-fleet").is_some());
    });
}

#[gpui_kit::test]
fn sidebar_collapses_to_icon_rail_and_expands(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("collapse-sidebar").is_some());

        window.click("collapse-sidebar", app);
        window.render_frame(app);
        assert!(view.read(app).sidebar_collapsed);
        assert!(window.try_find("nav-terminal").is_some());
        assert!(window.try_find("expand-sidebar").is_some());
        assert!(window.try_find("collapse-sidebar").is_none());

        window.click("nav-snippets", app);
        window.render_frame(app);
        assert_eq!(view.read(app).model.active_section, AppSection::Snippets);

        window.click("expand-sidebar", app);
        window.render_frame(app);
        assert!(!view.read(app).sidebar_collapsed);
        assert!(window.try_find("collapse-sidebar").is_some());
        assert!(window.try_find("toggle-sidebar").is_some());

        window.click("toggle-sidebar", app);
        window.render_frame(app);
        assert!(view.read(app).sidebar_collapsed);
        assert!(window.try_find("expand-sidebar").is_some());
    });
}

#[gpui_kit::test]
fn snippets_add_edit_delete_and_validate_in_demo(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-snippets", app);
        window.render_frame(app);
        assert!(window.try_find("snippets-scroll").is_some());
        assert!(window.try_find("snippet-search-input").is_some());

        let search = view
            .read(app)
            .snippet_search_input
            .clone()
            .expect("snippet search input");
        search.update(app, |state, cx| {
            state.set_value("df", window, cx);
        });
        window.render_frame(app);
        assert!(window.try_find("snippet-run-1").is_some());
        assert!(window.try_find("snippet-run-2").is_none());
        search.update(app, |state, cx| {
            state.set_value("", window, cx);
        });
        window.render_frame(app);

        window.click("snippet-save", app);
        window.render_frame(app);
        assert_eq!(view.read(app).snippets.len(), 3);
        assert!(view.read(app).snippet_error.is_some());

        view.update(app, |shell, cx| {
            let name = shell.snippet_name_input.clone().expect("name input");
            let command = shell.snippet_command_input.clone().expect("command input");
            name.update(cx, |state, cx| state.set_value("看负载", window, cx));
            command.update(cx, |state, cx| state.set_value("uptime", window, cx));
        });
        window.click("snippet-save", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .snippets
                .iter()
                .any(|snippet| snippet.name == "看负载" && snippet.command == "uptime")
        );
        assert!(view.read(app).snippet_error.is_none());

        let id = view.read(app).snippets.last().expect("snippet").id;
        window.click(format!("snippet-edit-{id}"), app);
        window.render_frame(app);
        assert_eq!(view.read(app).snippet_editing, Some(id));
        view.update(app, |shell, cx| {
            let command = shell.snippet_command_input.clone().expect("command input");
            command.update(cx, |state, cx| state.set_value("uptime -p", window, cx));
        });
        window.click("snippet-save", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .snippets
                .iter()
                .any(|snippet| snippet.command == "uptime -p")
        );
        assert!(view.read(app).snippet_editing.is_none());

        window.click(format!("snippet-delete-{id}"), app);
        window.render_frame(app);
        assert_eq!(view.read(app).snippet_confirm_delete, Some(id));
        assert!(
            window
                .try_find(format!("snippet-delete-confirm-{id}"))
                .is_some()
        );
        window.click(format!("snippet-delete-cancel-{id}"), app);
        window.render_frame(app);
        assert!(view.read(app).snippet_confirm_delete.is_none());
        assert!(
            view.read(app)
                .snippets
                .iter()
                .any(|snippet| snippet.id == id)
        );

        window.click(format!("snippet-delete-{id}"), app);
        window.render_frame(app);
        window.click(format!("snippet-delete-confirm-{id}"), app);
        window.render_frame(app);
        assert!(
            !view
                .read(app)
                .snippets
                .iter()
                .any(|snippet| snippet.id == id)
        );

        // Dangerous commands need an explicit confirmation before running.
        view.update(app, |shell, cx| {
            let name = shell.snippet_name_input.clone().expect("name input");
            let command = shell.snippet_command_input.clone().expect("command input");
            name.update(cx, |state, cx| state.set_value("清理", window, cx));
            command.update(cx, |state, cx| {
                state.set_value("rm -rf /tmp/orbitdesk-demo", window, cx)
            });
        });
        window.click("snippet-save", app);
        window.render_frame(app);
        let dangerous_id = view.read(app).snippets.last().expect("snippet").id;
        window.click(format!("snippet-run-{dangerous_id}"), app);
        window.render_frame(app);
        assert_eq!(view.read(app).snippet_confirm_run, Some(dangerous_id));
        window.click(format!("snippet-run-confirm-{dangerous_id}"), app);
        window.render_frame(app);
        assert!(view.read(app).snippet_confirm_run.is_none());
        assert!(view.read(app).model.activity.contains("预览模式"));
    });
}

#[gpui_kit::test]
fn hosts_grid_view_toggle_keeps_selection_and_actions(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        assert_eq!(view.read(app).host_view, super::HostViewMode::List);

        window.click("host-view-grid", app);
        window.render_frame(app);
        assert_eq!(view.read(app).host_view, super::HostViewMode::Grid);
        assert!(window.try_find("node-gpu-lab-03").is_some());

        window.click("node-gpu-lab-03", app);
        window.render_frame(app);
        assert_eq!(view.read(app).model.selected_node, Some(2));
        assert!(window.try_find("toggle-status").is_some());

        window.click("toggle-status", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .model
                .selected()
                .expect("selected")
                .is_online()
        );

        window.click("host-view-list", app);
        window.render_frame(app);
        assert_eq!(view.read(app).host_view, super::HostViewMode::List);
        assert!(window.try_find("node-gpu-lab-03").is_some());
    });
}

#[test]
fn session_log_cleaning_strips_ansi_and_applies_overwrites() {
    let cleaned =
        super::terminal::clean_terminal_output(b"\x1b[32mops@host\x1b[0m:~$ ls\r\nfile-a\r\n");
    assert_eq!(cleaned, "ops@host:~$ ls\nfile-a\n");

    let cleaned =
        super::terminal::clean_terminal_output(b"\x1b]0;title\x07loading 10%\rloading 100%\n");
    assert_eq!(cleaned, "loading 100%\n");

    let cleaned = super::terminal::clean_terminal_output(b"abc\x08d\n");
    assert_eq!(cleaned, "abd\n");

    let mut log = String::new();
    let mut truncated = false;
    let chunk = "汉".repeat(super::terminal::MAX_SESSION_LOG_BYTES);
    let removed = super::terminal::push_bounded_session_log(&mut log, &chunk, &mut truncated);
    assert!(removed > 0);
    assert!(truncated);
    assert!(log.len() <= super::terminal::MAX_SESSION_LOG_BYTES);
    assert!(log.chars().all(|character| character == '汉'));
    assert_eq!(
        super::logs::sanitize_log_file_stem("edge-gateway-01"),
        "edge-gateway-01"
    );
    assert_eq!(super::logs::sanitize_log_file_stem("主机 A/1"), "A-1");
    assert_eq!(super::logs::sanitize_log_file_stem("!!!"), "session");
}

#[test]
fn dangerous_snippet_commands_are_detected() {
    assert!(super::snippets::is_dangerous_command("rm -rf /tmp/demo"));
    assert!(super::snippets::is_dangerous_command("sudo reboot"));
    assert!(super::snippets::is_dangerous_command("mkfs.ext4 /dev/sdb"));
    assert!(!super::snippets::is_dangerous_command("df -h"));
    assert!(!super::snippets::is_dangerous_command("echo asphalt"));
}

#[test]
fn snippet_search_matches_name_and_command() {
    let snippet = super::snippets::SnippetEntry {
        id: 1,
        name: "磁盘占用".to_owned(),
        command: "df -h".to_owned(),
    };
    assert!(super::snippets::snippet_matches_query(&snippet, ""));
    assert!(super::snippets::snippet_matches_query(&snippet, "磁盘"));
    assert!(super::snippets::snippet_matches_query(&snippet, "df"));
    assert!(!super::snippets::snippet_matches_query(&snippet, "uptime"));
}

#[gpui_kit::test]
fn session_logs_page_shows_preview_and_clears_live_tab_output(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-logs", app);
        window.render_frame(app);
        assert_eq!(view.read(app).model.active_section, AppSection::Logs);
        assert!(window.try_find("session-log-scroll").is_some());
        assert!(window.try_find("session-log-filter").is_some());
        assert!(window.try_find("session-log-copy").is_some());

        view.update(app, |shell, cx| {
            let mut emulator = TerminalEmulator::new(TerminalConfig {
                size: TerminalSize::new(80, 12).expect("size"),
                scrollback: 500,
            })
            .expect("emulator");
            emulator.feed(b"welcome\r\n");
            let snapshot = emulator.snapshot();
            let focus = cx.focus_handle();
            shell.terminal_tabs.push(LiveTerminal {
                id: 7,
                node_id: "log-node".to_owned(),
                node_name: "log-node".to_owned(),
                endpoint: "ops@log-node:22".to_owned(),
                emulator,
                snapshot,
                scroll_remainder: 0.,
                session: None,
                status: TerminalStatus::Connected,
                focus,
                grid_bounds: Default::default(),
                selection: None,
                search: None,
                pending_commands: Vec::new(),
                output_log: "hello log\nsecond line\n".to_owned(),
                output_log_chars: "hello log\nsecond line\n".chars().count(),
                output_log_truncated: false,
                session_generation: 0,
            });
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("session-log-tab-7").is_some());
        assert!(window.try_find("session-log-clear").is_some());

        window.click("session-log-clear", app);
        window.render_frame(app);
        assert_eq!(view.read(app).log_clear_confirm, Some(7));
        assert!(window.try_find("session-log-clear-confirm").is_some());
        window.click("session-log-clear-confirm", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_tabs[0].output_log.is_empty());
        assert_eq!(view.read(app).terminal_tabs[0].output_log_chars, 0);
        assert!(view.read(app).log_clear_confirm.is_none());
    });
}

#[gpui_kit::test]
fn system_auto_refresh_toggle_persists_in_workspace_settings(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));
    cx.update(|_, app| {
        assert!(view.read(app).system_auto_refresh);
        view.update(app, |shell, cx| shell.toggle_system_auto_refresh(cx));
        assert!(!view.read(app).system_auto_refresh);
    });

    let reopened = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("reopen");
    let settings = reopened.settings_blocking().expect("settings");
    assert!(!settings.auto_refresh);
    assert!(!settings.auto_refresh_enabled());

    cx.update(|_, app| {
        view.update(app, |shell, cx| shell.toggle_system_auto_refresh(cx));
        assert!(view.read(app).system_auto_refresh);
    });
    let settings = reopened.settings_blocking().expect("settings");
    assert!(settings.auto_refresh);
}

#[gpui_kit::test]
fn terminal_font_zoom_buttons_update_preview_terminal(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-terminal", app);
        window.render_frame(app);
        assert!(window.try_find("terminal-font-inc").is_some());
        assert!(window.try_find("terminal-font-dec").is_some());
        assert!(window.try_find("terminal-copy-screen").is_some());

        window.click("terminal-font-inc", app);
        window.render_frame(app);
        assert!((view.read(app).terminal_font_size - 13.5).abs() < 0.01);

        window.click("terminal-font-dec", app);
        window.render_frame(app);
        assert!((view.read(app).terminal_font_size - 12.5).abs() < 0.01);

        for _ in 0..20 {
            window.click("terminal-font-dec", app);
            window.render_frame(app);
        }
        assert!((view.read(app).terminal_font_size - 9.0).abs() < 0.01);
    });
}

#[gpui_kit::test]
fn terminal_font_zoom_persists_in_workspace_settings(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));
    cx.update(|window, app| {
        window.render_frame(app);
        view.update(app, |shell, cx| {
            shell.zoom_terminal_font(1.0, window, cx);
        });
        assert!((view.read(app).terminal_font_size - 13.5).abs() < 0.01);
    });
    let reopened = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("reopen");
    let settings = reopened.settings_blocking().expect("settings");
    assert_eq!(
        settings
            .extra
            .get("ui.terminalFontSize")
            .and_then(|value| value.as_f64()),
        Some(13.5)
    );
}

#[gpui_kit::test]
fn known_hosts_page_lists_fingerprints_and_confirms_reset(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-known-hosts", app);
        window.render_frame(app);
        assert_eq!(view.read(app).model.active_section, AppSection::KnownHosts);
        assert!(window.try_find("known-hosts-scroll").is_some());
        assert!(window.try_find("known-host-probe-gpu-lab-03").is_some());

        window.click("known-host-reset-gpu-lab-03", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app).known_host_reset_confirm.as_deref(),
            Some("gpu-lab-03")
        );
        assert!(
            window
                .try_find("known-host-reset-confirm-gpu-lab-03")
                .is_some()
        );

        window.click("known-host-reset-cancel-gpu-lab-03", app);
        window.render_frame(app);
        assert!(view.read(app).known_host_reset_confirm.is_none());

        window.click("known-host-reset-gpu-lab-03", app);
        window.render_frame(app);
        window.click("known-host-reset-confirm-gpu-lab-03", app);
        window.render_frame(app);
        assert!(view.read(app).model.activity.contains("预览工作区"));
        assert!(view.read(app).known_host_reset_confirm.is_none());
    });
}

#[gpui_kit::test]
fn settings_dialog_toggles_preferences_and_closes(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("open-settings", app);
        window.render_frame(app);
        assert!(view.read(app).settings_open);
        assert!(window.try_find("settings-dialog").is_some());
        assert!(window.try_find("settings-sidebar").is_none());

        window.click("settings-host-view-grid", app);
        window.render_frame(app);
        assert_eq!(view.read(app).host_view, super::HostViewMode::Grid);

        window.click("settings-font-inc", app);
        window.render_frame(app);
        assert!((view.read(app).terminal_font_size - 13.5).abs() < 0.01);

        window.click("settings-auto-refresh", app);
        window.render_frame(app);
        assert!(!view.read(app).system_auto_refresh);

        window.click("settings-done", app);
        window.render_frame(app);
        assert!(!view.read(app).settings_open);
        assert!(window.try_find("settings-dialog").is_none());
    });
}

#[gpui_kit::test]
fn sidebar_state_and_snippets_persist_in_runtime_settings(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("toggle-sidebar", app);
        window.render_frame(app);
        assert!(view.read(app).sidebar_collapsed);
        window.click("nav-snippets", app);
        window.render_frame(app);
        view.update(app, |shell, cx| {
            let name = shell.snippet_name_input.clone().expect("name input");
            let command = shell.snippet_command_input.clone().expect("command input");
            name.update(cx, |state, cx| state.set_value("磁盘", window, cx));
            command.update(cx, |state, cx| state.set_value("df -h", window, cx));
        });
        window.click("snippet-save", app);
        window.render_frame(app);
    });

    let reopened = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("reopen");
    let settings = reopened.settings_blocking().expect("settings");
    assert_eq!(
        settings
            .extra
            .get("ui.sidebarCollapsed")
            .and_then(|value| value.as_bool()),
        Some(true)
    );
    assert!(super::shell::load_sidebar_collapsed(&reopened));
    let snippets = super::snippets::load_snippets(&reopened);
    assert_eq!(snippets.len(), 1);
    assert_eq!(snippets[0].name, "磁盘");
    assert_eq!(snippets[0].command, "df -h");
}

#[gpui_kit::test]
fn command_palette_opens_filters_selects_and_toggles(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(super::bind_command_keys);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    let open_shortcut = if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-shift-p"
    };

    cx.update(|window, app| {
        window.render_frame(app);
        let shell_focus = view
            .read(app)
            .shell_focus
            .clone()
            .expect("shell focus handle");
        shell_focus.focus(window, app);
        window.render_frame(app);
        assert!(window.try_find("open-command-palette").is_some());
        assert!(window.try_find("command-palette").is_none());

        window.click("open-command-palette", app);
        window.render_frame(app);
        assert!(window.try_find("command-palette").is_some());
        assert!(view.read(app).command_palette.is_some());

        window.input("系统", app);
        window.render_frame(app);
        assert!(window.try_find("palette-command-nav-system").is_some());
        assert!(window.try_find("palette-command-nav-fleet").is_none());

        window.press("enter", app);
        window.render_frame(app);
        assert_eq!(view.read(app).model.active_section, AppSection::System);
        assert!(view.read(app).command_palette.is_none());
        assert!(window.try_find("command-palette").is_none());
    });

    cx.update(|window, app| {
        window.press(open_shortcut, app);
        window.render_frame(app);
        assert!(window.try_find("command-palette").is_some());

        window.press("escape", app);
        window.render_frame(app);
        assert!(view.read(app).command_palette.is_none());
        assert!(window.try_find("command-palette").is_none());
    });

    cx.update(|window, app| {
        window.press(open_shortcut, app);
        window.render_frame(app);
        assert!(window.try_find("command-palette").is_some());

        window.press("down", app);
        window.render_frame(app);
        window.press("enter", app);
        window.render_frame(app);
        assert_eq!(view.read(app).model.active_section, AppSection::Terminal);
        assert!(view.read(app).command_palette.is_none());
    });

    cx.update(|window, app| {
        window.press(open_shortcut, app);
        window.render_frame(app);
        assert!(window.try_find("command-palette").is_some());
        window.press(open_shortcut, app);
        window.render_frame(app);
        assert!(view.read(app).command_palette.is_none());
    });
}

#[gpui_kit::test]
fn native_shell_renders_real_sqlite_nodes(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = RuntimePaths::for_data_dir(temp.path());
    let runtime = NativeRuntime::open(paths).expect("runtime");
    let created = runtime
        .create_node_blocking(MachineInput {
            name: Some("SQLite Production".to_owned()),
            host: Some("10.1.2.3".to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("secret")),
            ..MachineInput::default()
        })
        .expect("create node");
    let expected_id = format!("node-{}", created.id);
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find(expected_id.clone()).is_some());
        assert!(window.try_find("node-edge-gateway-01").is_none());
        assert!(window.try_find("probe-host-key").is_some());
        assert!(window.try_find("toggle-status").is_some());
        assert_eq!(view.read(app).model.nodes.len(), 1);
        assert_eq!(
            view.read(app).runtime_status(),
            Some(RuntimeStatus::Open {
                has_password: false
            })
        );
    });
}

#[gpui_kit::test]
fn group_filters_and_search_narrow_visible_rows_and_restore(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("node-gpu-lab-03").is_some());

        window.click("filter-group-0", app);
        window.render_frame(app);
        assert_eq!(view.read(app).node_group_filter.as_deref(), Some("生产"));
        assert!(window.try_find("node-gpu-lab-03").is_some());
        assert!(window.try_find("node-staging-db-02").is_none());

        window.click("filter-group-1", app);
        window.render_frame(app);
        assert_eq!(view.read(app).node_group_filter.as_deref(), Some("预发"));
        assert!(window.try_find("node-gpu-lab-03").is_none());
        assert!(window.try_find("node-staging-db-02").is_some());

        window.click("filter-all", app);
        window.render_frame(app);
        assert!(view.read(app).node_group_filter.is_none());
        assert!(window.try_find("node-gpu-lab-03").is_some());

        let search = view.read(app).search_input.clone().expect("search input");
        search.update(app, |state, cx| {
            state.set_value("gpu", window, cx);
        });
        window.render_frame(app);
        assert!(window.try_find("node-gpu-lab-03").is_some());
        assert!(window.try_find("node-edge-gateway-01").is_none());
    });
}

#[gpui_kit::test]
fn node_editor_creates_edits_and_deletes_real_nodes(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = RuntimePaths::for_data_dir(temp.path());
    let runtime = NativeRuntime::open(paths).expect("runtime");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("new-node").is_some());

        window.click("new-node", app);
        window.render_frame(app);
        assert!(window.try_find("node-form-name").is_some());

        window.click("node-form-submit", app);
        window.render_frame(app);
        assert!(window.try_find("node-form-error").is_some());
        assert!(window.try_find("node-form-name").is_some());
        assert!(view.read(app).model.nodes.is_empty());

        let (name, host, port, user, password, group, remark) = {
            let shell = view.read(app);
            let editor = shell.node_editor.as_ref().expect("editor");
            (
                editor.name.clone(),
                editor.host.clone(),
                editor.port.clone(),
                editor.user.clone(),
                editor.password.clone(),
                editor.group.clone(),
                editor.remark.clone(),
            )
        };
        name.update(app, |state, cx| {
            state.set_value("Prod Gateway", window, cx);
        });
        host.update(app, |state, cx| {
            state.set_value("10.20.30.40", window, cx);
        });
        port.update(app, |state, cx| state.set_value("2222", window, cx));
        user.update(app, |state, cx| state.set_value("deploy", window, cx));
        password.update(app, |state, cx| state.set_value("s3cret", window, cx));
        group.update(app, |state, cx| state.set_value("prod", window, cx));
        remark.update(app, |state, cx| {
            state.set_value("primary edge", window, cx);
        });
        window.render_frame(app);
        window.click("node-form-submit", app);
        window.render_frame(app);

        {
            let shell = view.read(app);
            assert!(shell.node_editor.is_none());
            assert_eq!(shell.model.nodes.len(), 1);
            let node = &shell.model.nodes[0];
            assert_eq!(node.name, "Prod Gateway");
            assert_eq!(node.host, "10.20.30.40");
            assert_eq!(node.port, 2222);
            assert_eq!(node.user, "deploy");
            assert_eq!(node.auth_method, AuthMethod::Password);
            assert!(node.has_credential);
            assert_eq!(node.group, "prod");
            assert_eq!(node.remark, "primary edge");
            assert!(shell.model.activity.contains("已创建节点"));
        }

        window.click("edit-node", app);
        window.render_frame(app);
        assert!(window.try_find("node-form-name").is_some());
        let (name, port) = {
            let shell = view.read(app);
            let editor = shell.node_editor.as_ref().expect("editor");
            (editor.name.clone(), editor.port.clone())
        };
        assert_eq!(name.read(app).value().to_string(), "Prod Gateway");
        name.update(app, |state, cx| {
            state.set_value("Prod Gateway 2", window, cx);
        });
        port.update(app, |state, cx| state.set_value("2200", window, cx));
        window.render_frame(app);
        window.click("node-form-submit", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            let node = &shell.model.nodes[0];
            assert_eq!(node.name, "Prod Gateway 2");
            assert_eq!(node.port, 2200);
            assert_eq!(node.auth_method, AuthMethod::Password);
            assert!(node.has_credential);
            assert!(shell.model.activity.contains("已保存节点"));
        }

        window.click("edit-node", app);
        window.render_frame(app);
        window.click("auth-key", app);
        window.render_frame(app);
        window.click("node-form-submit", app);
        window.render_frame(app);
        assert!(window.try_find("node-form-error").is_some());
        let (key_path, key_material) = {
            let shell = view.read(app);
            let editor = shell.node_editor.as_ref().expect("editor");
            assert_eq!(editor.auth_method, AuthMethodChoice::Key);
            (editor.key_path.clone(), editor.key_material.clone())
        };
        key_material.update(app, |state, cx| {
            state.set_value(
                "-----BEGIN OPENSSH PRIVATE KEY-----\npreview\n-----END OPENSSH PRIVATE KEY-----",
                window,
                cx,
            );
        });
        key_path.update(app, |state, cx| {
            state.set_value("~/.ssh/id_ed25519", window, cx);
        });
        window.render_frame(app);
        window.click("node-form-submit", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            assert!(shell.node_editor.is_none());
            let node = &shell.model.nodes[0];
            assert_eq!(node.auth_method, AuthMethod::Key);
            assert!(node.has_credential);
        }

        window.click("edit-node", app);
        window.render_frame(app);
        assert!(window.try_find("node-reset-host-key").is_some());
        window.click("node-reset-host-key", app);
        window.render_frame(app);
        assert!(window.try_find("node-reset-host-key-confirm").is_some());
        window.click("node-reset-host-key-cancel", app);
        window.render_frame(app);
        assert!(
            !view
                .read(app)
                .node_editor
                .as_ref()
                .expect("editor")
                .reset_host_key_confirm
        );
        window.click("node-reset-host-key", app);
        window.render_frame(app);
        window.click("node-reset-host-key-confirm", app);
        window.render_frame(app);
        assert!(view.read(app).model.activity.contains("已重置"));
        assert!(
            !view
                .read(app)
                .node_editor
                .as_ref()
                .expect("editor")
                .reset_host_key_confirm
        );
        window.click("node-modal-cancel", app);
        window.render_frame(app);
        assert!(view.read(app).node_editor.is_none());

        window.click("delete-node", app);
        window.render_frame(app);
        assert!(window.try_find("delete-confirm").is_some());
        window.click("delete-cancel", app);
        window.render_frame(app);
        assert!(window.try_find("delete-confirm").is_none());
        assert_eq!(view.read(app).model.nodes.len(), 1);

        window.click("delete-node", app);
        window.render_frame(app);
        window.click("delete-confirm", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            assert!(shell.model.nodes.is_empty());
            assert!(shell.delete_confirm.is_none());
            assert!(shell.model.activity.contains("已删除节点"));
        }
    });
}

#[gpui_kit::test]
fn workspace_backup_dialog_exports_and_restores_workspace(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    runtime
        .create_node_blocking(MachineInput {
            name: Some("Backup UI Node".to_owned()),
            host: Some("192.0.2.10".to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("secret")),
            ..MachineInput::default()
        })
        .expect("create node");
    let runtime_handle = runtime.clone();
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));
    let backup_path = temp.path().join("ui-workspace.orbitbackup");

    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            shell.open_backup_export(window, cx);
        });
        window.render_frame(app);
        assert!(window.try_find("backup-dialog").is_some());
        let (path, password, confirm) = {
            let dialog = view.read(app).backup_dialog.as_ref().expect("dialog");
            (
                dialog.path.clone(),
                dialog.password.clone(),
                dialog.confirm.clone(),
            )
        };
        path.update(app, |state, cx| {
            state.set_value(backup_path.to_string_lossy().into_owned(), window, cx)
        });
        password.update(app, |state, cx| {
            state.set_value("correct-horse-battery", window, cx)
        });
        confirm.update(app, |state, cx| {
            state.set_value("correct-horse-battery", window, cx)
        });
        window.render_frame(app);
        window.click("backup-submit", app);
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        let finished = cx.update(|_, app| {
            view.read(app).backup_dialog.as_ref().is_some_and(|dialog| {
                !dialog.busy
                    && dialog
                        .status
                        .as_deref()
                        .unwrap_or_default()
                        .contains("已导出加密备份")
            })
        });
        if finished {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "backup export timed out"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("backup-status").is_some());
        assert!(backup_path.is_file());
    });

    runtime_handle
        .create_node_blocking(MachineInput {
            name: Some("After Export Node".to_owned()),
            host: Some("192.0.2.20".to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("secret")),
            ..MachineInput::default()
        })
        .expect("create after-export node");

    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            shell.open_backup_restore(window, cx);
        });
        window.render_frame(app);
        let (path, password) = {
            let dialog = view
                .read(app)
                .backup_dialog
                .as_ref()
                .expect("restore dialog");
            (dialog.path.clone(), dialog.password.clone())
        };
        path.update(app, |state, cx| {
            state.set_value(backup_path.to_string_lossy().into_owned(), window, cx)
        });
        password.update(app, |state, cx| {
            state.set_value("correct-horse-battery", window, cx)
        });
        window.render_frame(app);
        window.click("backup-submit", app);
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        cx.run_until_parked();
        let restored = cx.update(|_, app| {
            let shell = view.read(app);
            shell.backup_dialog.is_none() && shell.model.activity.contains("已恢复加密备份")
        });
        if restored {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "backup restore timed out"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    cx.update(|window, app| {
        window.render_frame(app);
        let shell = view.read(app);
        assert_eq!(shell.model.nodes.len(), 1);
        assert_eq!(shell.model.nodes[0].name, "Backup UI Node");
        assert!(
            fs::read_dir(temp.path().join("backup-recovery"))
                .expect("recovery directory")
                .next()
                .is_some()
        );
    });
}

#[gpui_kit::test]
fn port_forward_dialog_validates_and_surfaces_host_key_gate(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let node = runtime
        .create_node_blocking(MachineInput {
            name: Some("Forward Node".to_owned()),
            host: Some("127.0.0.1".to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("secret")),
            ..MachineInput::default()
        })
        .expect("create node");
    runtime
        .record_status_blocking(
            node.id.as_str(),
            MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(1),
                latency_ms: Some(8),
                refresh_error: None,
            },
        )
        .expect("record online");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            shell.open_port_forward_dialog(window, cx);
        });
        window.render_frame(app);
        assert!(window.try_find("forward-dialog").is_some());
        let (local_port, remote_host, remote_port) = {
            let dialog = view
                .read(app)
                .forward_dialog
                .as_ref()
                .expect("forward dialog");
            (
                dialog.local_port.clone(),
                dialog.remote_host.clone(),
                dialog.remote_port.clone(),
            )
        };
        local_port.update(app, |state, cx| state.set_value("70000", window, cx));
        window.render_frame(app);
        window.click("forward-submit", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .forward_dialog
                .as_ref()
                .and_then(|dialog| dialog.error.as_deref())
                .unwrap_or_default()
                .contains("本地端口")
        );

        local_port.update(app, |state, cx| state.set_value("8080", window, cx));
        remote_host.update(app, |state, cx| state.set_value("127.0.0.1", window, cx));
        remote_port.update(app, |state, cx| state.set_value("80", window, cx));
        window.render_frame(app);
        window.click("forward-submit", app);
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            view.read(app)
                .forward_dialog
                .as_ref()
                .is_some_and(|dialog| {
                    !dialog.busy
                        && dialog
                            .error
                            .as_deref()
                            .unwrap_or_default()
                            .contains("SSH_HOST_KEY_UNKNOWN")
                })
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "port forward error timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("forward-error").is_some());
        window.click("forward-cancel", app);
        window.render_frame(app);
        assert!(view.read(app).forward_dialog.is_none());
    });
}

#[gpui_kit::test]
fn preview_mode_node_editor_explains_that_changes_are_not_persisted(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("new-node", app);
        window.render_frame(app);

        let (host, password) = {
            let shell = view.read(app);
            let editor = shell.node_editor.as_ref().expect("editor");
            (editor.host.clone(), editor.password.clone())
        };
        host.update(app, |state, cx| {
            state.set_value("10.0.0.9", window, cx);
        });
        password.update(app, |state, cx| state.set_value("secret", window, cx));
        window.render_frame(app);
        window.click("node-form-submit", app);
        window.render_frame(app);

        let shell = view.read(app);
        assert!(shell.node_editor.is_some());
        assert!(
            shell
                .node_editor
                .as_ref()
                .and_then(|editor| editor.error.as_deref())
                .unwrap_or_default()
                .contains("预览工作区")
        );
        assert_eq!(shell.model.nodes.len(), 4);
    });
}

fn stroke(key: &str, key_char: Option<&str>, modifiers: Modifiers) -> Keystroke {
    Keystroke {
        modifiers,
        key: key.to_owned(),
        key_char: key_char.map(str::to_owned),
    }
}

#[test]
fn terminal_keystrokes_map_to_pty_bytes() {
    let plain = Modifiers::default();
    assert_eq!(
        terminal_bytes_for_keystroke(&stroke("a", Some("a"), plain), false),
        Some(vec![b'a'])
    );
    assert_eq!(
        terminal_bytes_for_keystroke(&stroke("enter", None, plain), false),
        Some(vec![b'\r'])
    );
    assert_eq!(
        terminal_bytes_for_keystroke(&stroke("backspace", None, plain), false),
        Some(vec![0x7f])
    );
    assert_eq!(
        terminal_bytes_for_keystroke(&stroke("tab", None, plain), false),
        Some(vec![b'\t'])
    );
    assert_eq!(
        terminal_bytes_for_keystroke(
            &stroke(
                "tab",
                None,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
            false,
        ),
        Some(b"\x1b[Z".to_vec())
    );
    assert_eq!(
        terminal_bytes_for_keystroke(&stroke("up", None, plain), false),
        Some(b"\x1b[A".to_vec())
    );
    assert_eq!(
        terminal_bytes_for_keystroke(&stroke("up", None, plain), true),
        Some(b"\x1bOA".to_vec())
    );
    assert_eq!(
        terminal_bytes_for_keystroke(
            &stroke(
                "c",
                Some("c"),
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            false,
        ),
        Some(vec![0x03])
    );
    assert_eq!(
        terminal_bytes_for_keystroke(
            &stroke(
                "space",
                Some(" "),
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            ),
            false,
        ),
        Some(vec![0x00])
    );
    assert_eq!(
        terminal_bytes_for_keystroke(
            &stroke(
                "b",
                Some("b"),
                Modifiers {
                    alt: true,
                    ..Default::default()
                },
            ),
            false,
        ),
        Some(vec![0x1b, b'b'])
    );
    assert_eq!(
        terminal_bytes_for_keystroke(&stroke("escape", None, plain), false),
        Some(vec![0x1b])
    );
    assert_eq!(
        terminal_bytes_for_keystroke(&stroke("delete", None, plain), false),
        Some(b"\x1b[3~".to_vec())
    );
}

#[gpui_kit::test]
fn terminal_view_opens_live_session_gate_and_reconnect_state(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = RuntimePaths::for_data_dir(temp.path());
    let runtime = NativeRuntime::open(paths).expect("runtime");
    let mut ids = Vec::new();
    for name in ["Terminal Alpha", "Terminal Beta"] {
        let created = runtime
            .create_node_blocking(MachineInput {
                name: Some(name.to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(22),
                user: Some("ops".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("secret")),
                ..MachineInput::default()
            })
            .expect("create node");
        let id = created.id.to_string();
        runtime
            .record_status_blocking(
                &id,
                MachineStatusReport {
                    status: MachineStatus::Online,
                    checked_at: Some(1),
                    latency_ms: Some(12),
                    refresh_error: None,
                },
            )
            .expect("record online");
        ids.push(id);
    }
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));
    let second_id = ids[1].clone();

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-terminal", app);
        window.render_frame(app);
        let shell = view.read(app);
        assert_eq!(shell.terminal_tabs.len(), 1);
        assert_eq!(shell.terminal_tabs[0].node_id, ids[0]);
        assert_eq!(shell.active_terminal, Some(shell.terminal_tabs[0].id));
        assert!(window.try_find("terminal-surface").is_some());
    });

    cx.update(|window, app| {
        window.click("back-to-fleet", app);
        window.render_frame(app);
        window.click(format!("node-{second_id}"), app);
        window.render_frame(app);
        let shell = view.read(app);
        assert_eq!(shell.terminal_tabs.len(), 1);
        assert_eq!(shell.terminal_tabs[0].node_id, ids[0]);
        window.click("nav-terminal", app);
        window.render_frame(app);
        let shell = view.read(app);
        assert_eq!(shell.terminal_tabs.len(), 2);
        assert_eq!(
            shell.active_terminal,
            shell
                .terminal_tabs
                .iter()
                .find(|tab| tab.node_id == second_id)
                .map(|tab| tab.id)
        );
        window.click("close-terminal-session", app);
        window.render_frame(app);
        window.click("close-terminal-session", app);
        window.render_frame(app);
        let shell = view.read(app);
        assert!(shell.terminal_tabs.is_empty());
        assert!(shell.active_terminal.is_none());
        assert!(window.try_find("start-terminal-session").is_some());
    });

    cx.update(|window, app| {
        window.click("start-terminal-session", app);
        window.render_frame(app);
        let shell = view.read(app);
        assert_eq!(shell.terminal_tabs.len(), 1);
        assert_eq!(shell.terminal_tabs[0].node_id, ids[1]);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            view.read(app)
                .terminal_tabs
                .iter()
                .any(|tab| tab.node_id == ids[1] && matches!(tab.status, TerminalStatus::Failed(_)))
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "terminal session failure state timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        let shell = view.read(app);
        let live = shell
            .terminal_tabs
            .iter()
            .find(|tab| tab.node_id == ids[1])
            .expect("live terminal");
        match &live.status {
            TerminalStatus::Failed(message) => {
                assert!(message.contains("SSH_HOST_KEY_UNKNOWN"), "{message}");
            }
            _ => panic!("expected failed terminal state"),
        }
        assert!(window.try_find("reconnect-terminal").is_some());
        assert!(shell.model.activity.contains("会话失败"));
    });
}

#[gpui_kit::test]
fn terminal_scrollback_handles_wheel_shortcuts_and_return_to_latest(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, vcx) = cx.add_window_view(|_, _| OrbitShell::new());
    vcx.update(|window, app| {
        view.update(app, |shell, cx| {
            let mut emulator = TerminalEmulator::new(TerminalConfig {
                size: TerminalSize::new(40, 6).expect("terminal size"),
                scrollback: 200,
            })
            .expect("terminal emulator");
            for index in 0..200 {
                emulator.feed(format!("history-{index}\r\n").as_bytes());
            }
            let snapshot = emulator.snapshot();
            let focus = cx.focus_handle();
            shell.terminal_tabs.push(LiveTerminal {
                id: 99,
                node_id: "scrollback-node".to_owned(),
                node_name: "scrollback".to_owned(),
                endpoint: "ops@scrollback:22".to_owned(),
                emulator,
                snapshot,
                scroll_remainder: 0.,
                session: None,
                status: TerminalStatus::Connected,
                focus,
                grid_bounds: Default::default(),
                selection: None,
                search: None,
                pending_commands: Vec::new(),
                output_log: String::new(),
                output_log_chars: 0,
                output_log_truncated: false,
                session_generation: 0,
            });
            shell.active_terminal = Some(99);
            shell.model.select_section(AppSection::Terminal);
            cx.notify();
        });
        view.update(app, |shell, cx| {
            shell.sync_terminal_sizes(window, cx);
        });
        window.render_frame(app);
    });

    vcx.update(|window, app| {
        assert!(window.try_find("terminal-surface").is_some());
        assert!(window.try_find("terminal-scroll-bottom").is_none());
        let expected_size = super::terminal_size_for_window(window, 208.0, 12.5);
        let resized = &view.read(app).terminal_tabs[0].snapshot.size;
        assert_eq!((resized.cols, resized.rows), expected_size);

        let expected_selection = view.update(app, |shell, cx| {
            let live = shell.terminal_tabs.first_mut().expect("live terminal");
            let expected = (0..8)
                .map(|column| {
                    live.snapshot
                        .cell(0, column)
                        .map(|cell| cell.character)
                        .unwrap_or(' ')
                })
                .collect::<String>()
                .trim_end()
                .to_owned();
            live.selection = Some(TerminalSelection {
                anchor: (0, 0),
                focus: (0, 7),
            });
            shell.copy_terminal_selection(cx);
            expected
        });
        assert_eq!(
            app.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some(expected_selection.as_str())
        );
        assert!(view.read(app).model.activity.contains("已复制终端选区"));

        window.scroll("terminal-surface", ScrollDelta::Lines(point(0., 3.)), app);
        window.render_frame(app);
        assert_eq!(view.read(app).terminal_tabs[0].snapshot.display_offset, 3);
        assert!(view.read(app).terminal_tabs[0].selection.is_none());
        assert!(window.try_find("terminal-scroll-bottom").is_some());

        window.click("terminal-scroll-bottom", app);
        window.render_frame(app);
        assert_eq!(view.read(app).terminal_tabs[0].snapshot.display_offset, 0);
        assert!(window.try_find("terminal-scroll-bottom").is_none());

        window.click("terminal-surface", app);
        window.render_frame(app);
        window.press("shift-pageup", app);
        window.render_frame(app);
        let offset = view.read(app).terminal_tabs[0].snapshot.display_offset;
        assert!(offset > 0, "shift-pageup should scroll back");

        window.press("shift-end", app);
        window.render_frame(app);
        assert_eq!(view.read(app).terminal_tabs[0].snapshot.display_offset, 0);

        window.press("shift-home", app);
        window.render_frame(app);
        let offset = view.read(app).terminal_tabs[0].snapshot.display_offset;
        assert!(offset > 0, "shift-home should jump to the oldest output");

        window.click("terminal-search-open", app);
        window.render_frame(app);
        assert!(window.try_find("terminal-search-input").is_some());
        let search_input = view.read(app).terminal_tabs[0]
            .search
            .as_ref()
            .expect("terminal search")
            .input
            .clone();
        search_input.update(app, |state, cx| state.set_value("history-19", window, cx));
        view.update(app, |shell, cx| {
            shell.refresh_terminal_search(99, true, cx);
        });
        window.render_frame(app);
        let search = view.read(app).terminal_tabs[0]
            .search
            .as_ref()
            .expect("terminal search");
        assert!(search.matches.len() > 1);
        assert_eq!(search.active, Some(0));
        assert!(view.read(app).terminal_tabs[0].snapshot.display_offset > 0);

        window.click("terminal-search-next", app);
        assert_eq!(
            view.read(app).terminal_tabs[0]
                .search
                .as_ref()
                .and_then(|search| search.active),
            Some(1)
        );
        window.click("terminal-search-prev", app);
        assert_eq!(
            view.read(app).terminal_tabs[0]
                .search
                .as_ref()
                .and_then(|search| search.active),
            Some(0)
        );
        window.click("terminal-search-close", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_tabs[0].search.is_none());
        assert!(window.try_find("terminal-search-input").is_none());
    });
}

#[gpui_kit::test]
fn files_view_shows_preview_in_demo_and_reports_host_key_gate_in_runtime(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);

    {
        let (demo_view, demo_cx) = cx.add_window_view(|_, _| OrbitShell::new());
        demo_cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-files", app);
            window.render_frame(app);
            assert_eq!(demo_view.read(app).model.active_section, AppSection::Files);
            assert!(window.try_find("file-list").is_some());
            assert!(demo_view.read(app).file_browser.is_none());
        });
    }

    let temp = tempfile::tempdir().expect("tempdir");
    let paths = RuntimePaths::for_data_dir(temp.path());
    let runtime = NativeRuntime::open(paths).expect("runtime");
    let created = runtime
        .create_node_blocking(MachineInput {
            name: Some("Files Node".to_owned()),
            host: Some("127.0.0.1".to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("secret")),
            ..MachineInput::default()
        })
        .expect("create node");
    let node_id = created.id.to_string();
    runtime
        .record_status_blocking(
            &node_id,
            MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(1),
                latency_ms: Some(12),
                refresh_error: None,
            },
        )
        .expect("record online");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-files", app);
        window.render_frame(app);
        assert!(view.read(app).file_browser.is_some());
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            view.read(app)
                .file_browser
                .as_ref()
                .and_then(|browser| browser.error.as_ref())
                .is_some()
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "files browser error state timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        let shell = view.read(app);
        let browser = shell.file_browser.as_ref().expect("file browser");
        assert!(
            browser
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("SSH_HOST_KEY_UNKNOWN"),
            "{:?}",
            browser.error
        );
        assert!(window.try_find("files-retry").is_some());
    });

    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            let browser = shell.file_browser.as_mut().expect("file browser");
            browser.entries = vec![SftpEntry {
                name: "firmware.bin".to_owned(),
                path: "/firmware.bin".to_owned(),
                is_dir: false,
                is_symlink: false,
                size: 4096,
                modified_ms: None,
                permissions: Some(0o644),
            }];
            browser.error = None;
            browser.status = None;
            cx.notify();
        });
        window.render_frame(app);
        window.click("file-entry-firmware.bin", app);
        window.render_frame(app);
        let viewer = view.read(app).hex_viewer.as_ref().expect("hex viewer");
        assert!(viewer.loading);
        assert_eq!(viewer.path, "/firmware.bin");
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            view.read(app)
                .hex_viewer
                .as_ref()
                .is_some_and(|viewer| !viewer.loading && viewer.error.is_some())
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "hex preview error state timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("hex-viewer").is_some());
        assert!(window.try_find("hex-retry").is_some());
        let error = view
            .read(app)
            .hex_viewer
            .as_ref()
            .and_then(|viewer| viewer.error.as_deref())
            .unwrap_or_default();
        assert!(error.contains("SSH_HOST_KEY_UNKNOWN"), "{error}");
        view.update(app, |shell, cx| {
            let viewer = shell.hex_viewer.as_mut().expect("hex viewer");
            viewer.error = None;
            viewer.preview = Some(HexPreview {
                path: "/firmware.bin".to_owned(),
                bytes: vec![0, 1, b'A', 0xff],
                total_size: 4,
                truncated: false,
            });
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("hex-dump").is_some());
        window.click("hex-close", app);
        window.render_frame(app);
        assert!(view.read(app).hex_viewer.is_none());
    });
}

#[gpui_kit::test]
fn files_upload_queue_picker_retries_failures_and_cancels_tasks(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = RuntimePaths::for_data_dir(temp.path());
    let runtime = NativeRuntime::open(paths).expect("runtime");
    let created = runtime
        .create_node_blocking(MachineInput {
            name: Some("Upload Node".to_owned()),
            host: Some("127.0.0.1".to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("secret")),
            ..MachineInput::default()
        })
        .expect("create node");
    let node_id = created.id.to_string();
    runtime
        .record_status_blocking(
            &node_id,
            MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(1),
                latency_ms: Some(12),
                refresh_error: None,
            },
        )
        .expect("record online");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            shell.file_browser = Some(FileBrowser {
                node_id: node_id.clone(),
                node_name: "Upload Node".to_owned(),
                path: "/srv".to_owned(),
                parent: Some("/".to_owned()),
                entries: vec![SftpEntry {
                    name: "existing.txt".to_owned(),
                    path: "/srv/existing.txt".to_owned(),
                    is_dir: false,
                    is_symlink: false,
                    size: 12,
                    modified_ms: Some(1_700_000_000_000),
                    permissions: Some(0o644),
                }],
                loading: false,
                error: None,
                status: None,
                busy: None,
                uploads: Vec::new(),
                next_upload_id: 1,
                active_upload: None,
                file_action: None,
                clipboard: None,
                sort: FileSort::Name,
                bookmarks: Vec::new(),
                recent_directories: Vec::new(),
                navigation_loaded: false,
            });
            shell.model.select_section(AppSection::Files);
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("files-upload").is_some());
        window.click("files-upload", app);
        window.render_frame(app);
    });

    assert!(cx.did_prompt_for_paths());
    let local_a = temp.path().join("upload-a.txt");
    let local_b = temp.path().join("upload-b.txt");
    std::fs::write(&local_a, b"upload body a").expect("write local upload a");
    std::fs::write(&local_b, b"upload body b").expect("write local upload b");
    let selected = vec![local_a.clone(), local_b.clone()];
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.files);
        assert!(!options.directories);
        assert!(options.multiple);
        Some(selected.clone())
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            view.read(app).file_browser.as_ref().is_some_and(|browser| {
                browser.uploads.len() == 2
                    && browser.active_upload.is_none()
                    && browser
                        .uploads
                        .iter()
                        .all(|task| matches!(task.status, UploadTaskStatus::Failed(_)))
            })
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "upload queue failure state timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        let shell = view.read(app);
        let browser = shell.file_browser.as_ref().expect("file browser");
        assert!(browser.error.is_none());
        assert_eq!(browser.uploads.len(), 2);
        assert_eq!(browser.uploads[0].id, 1);
        assert_eq!(browser.uploads[0].remote_path, "/srv/upload-a.txt");
        assert_eq!(browser.uploads[1].id, 2);
        assert_eq!(browser.uploads[1].remote_path, "/srv/upload-b.txt");
        for task in &browser.uploads {
            let UploadTaskStatus::Failed(message) = &task.status else {
                panic!("expected failed upload task");
            };
            assert!(message.contains("SSH_HOST_KEY_UNKNOWN"), "{message}");
        }
        assert_eq!(browser.status.as_deref(), Some("上传队列：0 完成 · 2 失败"));
        assert!(window.try_find("upload-queue").is_some());
        assert!(window.try_find("upload-retry-1").is_some());
        assert!(window.try_find("upload-dismiss-1").is_some());
        assert!(window.try_find("upload-cancel-1").is_none());

        window.click("upload-dismiss-2", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app)
                .file_browser
                .as_ref()
                .expect("browser")
                .uploads
                .len(),
            1
        );

        window.click("upload-retry-1", app);
        window.render_frame(app);
        let task = &view
            .read(app)
            .file_browser
            .as_ref()
            .expect("browser")
            .uploads[0];
        assert!(matches!(
            task.status,
            UploadTaskStatus::Queued | UploadTaskStatus::Uploading
        ));
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            view.read(app).file_browser.as_ref().is_some_and(|browser| {
                browser.active_upload.is_none()
                    && browser
                        .uploads
                        .iter()
                        .all(|task| matches!(task.status, UploadTaskStatus::Failed(_)))
            })
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "upload retry failure state timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        let token = CancellationToken::new();
        view.update(app, |shell, cx| {
            let browser = shell.file_browser.as_mut().expect("file browser");
            browser.uploads.push(UploadTask {
                id: 3,
                local_path: PathBuf::from("/tmp/upload-local.txt"),
                local_name: "upload-local.txt".to_owned(),
                remote_path: "/srv/upload-local.txt".to_owned(),
                progress: Arc::new(Mutex::new(UploadProgress {
                    sent: 512,
                    total: Some(1024),
                })),
                cancel: token.clone(),
                status: UploadTaskStatus::Uploading,
            });
            browser.active_upload = Some(3);
            browser.status = Some("正在上传 upload-local.txt…".to_owned());
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("upload-cancel-3").is_some());
        window.click("upload-cancel-3", app);
        window.render_frame(app);
        assert!(token.is_cancelled());
        let shell = view.read(app);
        let browser = shell.file_browser.as_ref().expect("file browser");
        assert_eq!(
            browser.status.as_deref(),
            Some("正在取消上传 upload-local.txt…")
        );
    });
}

#[test]
fn upload_remote_paths_avoid_overwriting_existing_entries() {
    let entries = vec![
        SftpEntry {
            name: "notes.txt".to_owned(),
            path: "/srv/notes.txt".to_owned(),
            is_dir: false,
            is_symlink: false,
            size: 10,
            modified_ms: None,
            permissions: Some(0o644),
        },
        SftpEntry {
            name: "notes (1).txt".to_owned(),
            path: "/srv/notes (1).txt".to_owned(),
            is_dir: false,
            is_symlink: false,
            size: 10,
            modified_ms: None,
            permissions: Some(0o644),
        },
    ];
    assert_eq!(super::join_remote_path("/", "a.txt"), "/a.txt");
    assert_eq!(super::join_remote_path("/srv", "a.txt"), "/srv/a.txt");
    assert_eq!(super::unique_remote_name(&[], &[], "a.txt"), "a.txt");
    assert_eq!(
        super::unique_remote_name(&[], &["a.txt".to_owned()], "a.txt"),
        "a (1).txt"
    );
    assert_eq!(
        super::unique_remote_name(&entries, &[], "notes.txt"),
        "notes (2).txt"
    );
    assert_eq!(super::unique_remote_name(&entries, &[], "fresh"), "fresh");
}

#[test]
fn file_sort_keeps_directories_first_and_cycles_name_size_time() {
    let entry = |name: &str, is_dir: bool, size: u64, modified_ms: i64| SftpEntry {
        name: name.to_owned(),
        path: format!("/srv/{name}"),
        is_dir,
        is_symlink: false,
        size,
        modified_ms: Some(modified_ms),
        permissions: None,
    };
    let names = |entries: &[SftpEntry]| {
        entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect::<Vec<_>>()
    };

    let mut entries = vec![
        entry("zeta.txt", false, 10, 200),
        entry("logs", true, 0, 100),
        entry("alpha.txt", false, 30, 100),
    ];
    super::sort_file_entries(&mut entries, FileSort::Name);
    assert_eq!(names(&entries), vec!["logs", "alpha.txt", "zeta.txt"]);

    super::sort_file_entries(&mut entries, FileSort::Size);
    assert_eq!(names(&entries), vec!["logs", "alpha.txt", "zeta.txt"]);

    super::sort_file_entries(&mut entries, FileSort::Modified);
    assert_eq!(names(&entries), vec!["logs", "zeta.txt", "alpha.txt"]);
    assert_eq!(FileSort::Name.next(), FileSort::Size);
    assert_eq!(FileSort::Size.next(), FileSort::Modified);
    assert_eq!(FileSort::Modified.next(), FileSort::Name);

    let mut recent = vec!["/srv".to_owned(), "/var".to_owned()];
    assert!(super::remember_recent_directory(&mut recent, "/etc"));
    assert_eq!(recent, vec!["/etc", "/srv", "/var"]);
    assert!(!super::remember_recent_directory(&mut recent, "/etc"));
    for index in 0..20 {
        super::remember_recent_directory(&mut recent, &format!("/path-{index}"));
    }
    assert_eq!(recent.len(), 16);
}

#[gpui_kit::test]
fn folder_upload_preserves_nested_paths_and_avoids_root_conflicts(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|_, app| {
        view.update(app, |shell, cx| {
            shell.file_browser = Some(FileBrowser {
                node_id: "folder-node".to_owned(),
                node_name: "Folder Node".to_owned(),
                path: "/srv".to_owned(),
                parent: Some("/".to_owned()),
                entries: vec![SftpEntry {
                    name: "bundle".to_owned(),
                    path: "/srv/bundle".to_owned(),
                    is_dir: true,
                    is_symlink: false,
                    size: 0,
                    modified_ms: None,
                    permissions: Some(0o755),
                }],
                loading: false,
                error: None,
                status: None,
                busy: None,
                uploads: Vec::new(),
                next_upload_id: 1,
                active_upload: None,
                file_action: None,
                clipboard: None,
                sort: FileSort::Name,
                bookmarks: Vec::new(),
                recent_directories: Vec::new(),
                navigation_loaded: false,
            });
            shell.enqueue_upload_folder(
                PathBuf::from("/local/bundle"),
                vec![
                    LocalUploadFile {
                        local_path: PathBuf::from("/local/bundle/a.txt"),
                        relative_path: "bundle/a.txt".to_owned(),
                        size: 10,
                    },
                    LocalUploadFile {
                        local_path: PathBuf::from("/local/bundle/nested/b.txt"),
                        relative_path: "bundle/nested/b.txt".to_owned(),
                        size: 20,
                    },
                ],
                cx,
            );
        });
        let browser = view.read(app).file_browser.as_ref().expect("browser");
        assert_eq!(browser.uploads.len(), 2);
        assert_eq!(browser.uploads[0].remote_path, "/srv/bundle (1)/a.txt");
        assert_eq!(
            browser.uploads[1].remote_path,
            "/srv/bundle (1)/nested/b.txt"
        );
        assert_eq!(browser.uploads[1].local_name, "bundle/nested/b.txt");
        assert!(
            browser
                .status
                .as_deref()
                .unwrap_or_default()
                .contains("文件夹 bundle (1)")
        );
        view.update(app, |shell, cx| {
            shell.toggle_current_directory_bookmark(cx);
            assert_eq!(
                shell.file_browser.as_ref().expect("browser").bookmarks,
                vec!["/srv"]
            );
            shell.toggle_current_directory_bookmark(cx);
            assert!(
                shell
                    .file_browser
                    .as_ref()
                    .expect("browser")
                    .bookmarks
                    .is_empty()
            );
        });
    });
}

#[test]
fn editable_text_file_detection_covers_common_config_and_source_formats() {
    for name in [
        "notes.txt",
        "README.md",
        "compose.yaml",
        "config.json",
        "Dockerfile",
        ".env",
        "deploy.sh",
        "main.rs",
    ] {
        assert!(super::is_editable_text_file(name), "{name}");
    }
    for name in ["release.tar.gz", "photo.png", "app.bin", "video.mp4"] {
        assert!(!super::is_editable_text_file(name), "{name}");
    }
}

#[gpui_kit::test]
fn files_editor_loads_fails_saves_guards_unsaved_and_discards(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = RuntimePaths::for_data_dir(temp.path());
    let runtime = NativeRuntime::open(paths).expect("runtime");
    let created = runtime
        .create_node_blocking(MachineInput {
            name: Some("Editor Node".to_owned()),
            host: Some("127.0.0.1".to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("secret")),
            ..MachineInput::default()
        })
        .expect("create node");
    let node_id = created.id.to_string();
    runtime
        .record_status_blocking(
            &node_id,
            MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(1),
                latency_ms: Some(12),
                refresh_error: None,
            },
        )
        .expect("record online");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            shell.file_browser = Some(FileBrowser {
                node_id: node_id.clone(),
                node_name: "Editor Node".to_owned(),
                path: "/srv".to_owned(),
                parent: Some("/".to_owned()),
                entries: vec![SftpEntry {
                    name: "notes.txt".to_owned(),
                    path: "/srv/notes.txt".to_owned(),
                    is_dir: false,
                    is_symlink: false,
                    size: 11,
                    modified_ms: Some(1_700_000_000_000),
                    permissions: Some(0o644),
                }],
                loading: false,
                error: None,
                status: None,
                busy: None,
                uploads: Vec::new(),
                next_upload_id: 1,
                active_upload: None,
                file_action: None,
                clipboard: None,
                sort: FileSort::Name,
                bookmarks: Vec::new(),
                recent_directories: Vec::new(),
                navigation_loaded: false,
            });
            shell.model.select_section(AppSection::Files);
            cx.notify();
        });
        window.render_frame(app);
        window.click("file-entry-notes.txt", app);
        window.render_frame(app);
        assert!(view.read(app).file_editor.is_some());
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            view.read(app)
                .file_editor
                .as_ref()
                .is_some_and(|editor| !editor.loading && editor.error.is_some())
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "editor load failure timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        let shell = view.read(app);
        let editor = shell.file_editor.as_ref().expect("editor state");
        assert!(
            editor
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("SSH_HOST_KEY_UNKNOWN"),
            "{:?}",
            editor.error
        );
        assert!(window.try_find("editor-retry").is_some());
        assert!(window.try_find("editor-close").is_some());

        view.update(app, |shell, cx| {
            let editor = shell.file_editor.as_mut().expect("editor state");
            editor.loading = false;
            editor.error = None;
            editor.conflict = false;
            editor.original = "hello".to_owned();
            editor.revision = Some(FileRevision {
                size: 5,
                modified_ms: Some(1_700_000_000_000),
            });
            editor.status = Some("已加载 · 5 B".to_owned());
            let input = editor.input.clone();
            input.update(cx, |state, cx| state.set_value("hello", window, cx));
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("file-editor").is_some());
        assert!(window.try_find("editor-dirty").is_none());

        let input = view
            .read(app)
            .file_editor
            .as_ref()
            .expect("editor")
            .input
            .clone();
        input.update(app, |state, cx| state.set_value("hello edited", window, cx));
        window.render_frame(app);
        assert!(window.try_find("editor-dirty").is_some());

        window.click("editor-save", app);
        window.render_frame(app);
        assert!(view.read(app).file_editor.as_ref().expect("editor").saving);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            view.read(app).file_editor.as_ref().is_some_and(|editor| {
                !editor.saving
                    && editor
                        .error
                        .as_deref()
                        .unwrap_or_default()
                        .contains("保存失败")
            })
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "editor save failure timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        let shell = view.read(app);
        let editor = shell.file_editor.as_ref().expect("editor");
        assert!(
            editor
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("SSH_HOST_KEY_UNKNOWN"),
            "{:?}",
            editor.error
        );
        assert!(window.try_find("editor-error").is_some());

        window.click("editor-close", app);
        window.render_frame(app);
        assert!(window.try_find("editor-close-confirm").is_some());
        assert!(
            view.read(app)
                .file_editor
                .as_ref()
                .expect("editor")
                .confirm_close
        );

        window.click("editor-keep-editing", app);
        window.render_frame(app);
        assert!(window.try_find("editor-close-confirm").is_none());
        assert!(view.read(app).file_editor.is_some());

        window.click("editor-close", app);
        window.render_frame(app);
        assert!(window.try_find("editor-close-confirm").is_some());
        window.click("editor-discard", app);
        window.render_frame(app);
        assert!(view.read(app).file_editor.is_none());
        assert!(window.try_find("file-list").is_some());
    });
}

#[gpui_kit::test]
fn files_editor_save_as_prefills_path_and_reports_remote_errors(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(super::bind_command_keys);
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = RuntimePaths::for_data_dir(temp.path());
    let runtime = NativeRuntime::open(paths).expect("runtime");
    let created = runtime
        .create_node_blocking(MachineInput {
            name: Some("Save As Node".to_owned()),
            host: Some("127.0.0.1".to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("secret")),
            ..MachineInput::default()
        })
        .expect("create node");
    let node_id = created.id.to_string();
    runtime
        .record_status_blocking(
            &node_id,
            MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(1),
                latency_ms: Some(12),
                refresh_error: None,
            },
        )
        .expect("record online");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            shell.file_browser = Some(FileBrowser {
                node_id: node_id.clone(),
                node_name: "Save As Node".to_owned(),
                path: "/srv".to_owned(),
                parent: Some("/".to_owned()),
                entries: vec![SftpEntry {
                    name: "notes.txt".to_owned(),
                    path: "/srv/notes.txt".to_owned(),
                    is_dir: false,
                    is_symlink: false,
                    size: 5,
                    modified_ms: Some(1_700_000_000_000),
                    permissions: Some(0o644),
                }],
                loading: false,
                error: None,
                status: None,
                busy: None,
                uploads: Vec::new(),
                next_upload_id: 1,
                active_upload: None,
                file_action: None,
                clipboard: None,
                sort: FileSort::Name,
                bookmarks: Vec::new(),
                recent_directories: Vec::new(),
                navigation_loaded: false,
            });
            shell.model.select_section(AppSection::Files);
            cx.notify();
        });
        window.render_frame(app);
        window.click("file-entry-notes.txt", app);
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            view.read(app)
                .file_editor
                .as_ref()
                .is_some_and(|editor| !editor.loading && editor.error.is_some())
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "editor load timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            let editor = shell.file_editor.as_mut().expect("editor");
            editor.loading = false;
            editor.error = None;
            editor.conflict = false;
            editor.original = "alpha 42\nalpha 99\n".to_owned();
            editor.revision = Some(FileRevision {
                size: 18,
                modified_ms: None,
            });
            editor.encoding = TextEncoding::Utf16Le;
            editor.line_ending = LineEnding::Crlf;
            let input = editor.input.clone();
            input.update(cx, |state, cx| {
                state.set_value("alpha 42\nalpha 99\n", window, cx)
            });
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("editor-find-replace").is_some());
        window.click("editor-find-replace", app);
        window.render_frame(app);
        let input = view
            .read(app)
            .file_editor
            .as_ref()
            .expect("editor")
            .input
            .clone();
        assert!(input.read(app).search_session().open);
        assert!(input.read(app).search_session().replace_mode);
        let replaced = input.update(app, |state, cx| {
            state.set_search_regex(true, cx);
            state.set_search_query(r"alpha (\d+)", false, cx);
            state.replace_all_search_matches("value $1", window, cx)
        });
        assert_eq!(replaced, 2);
        assert_eq!(input.read(app).value().as_ref(), "value 42\nvalue 99\n");
        input.update(app, |state, cx| state.close_search(cx));
        input.update(app, |state, cx| state.focus(window, cx));
        window.render_frame(app);
        window.press("ctrl-shift-down", app);
        window.render_frame(app);
        assert_eq!(input.read(app).value().as_ref(), "value 99\nvalue 42\n");

        assert!(window.try_find("editor-save-as").is_some());

        window.click("editor-save-as", app);
        window.render_frame(app);
        assert!(window.try_find("editor-save-as-input").is_some());
        assert_eq!(
            view.read(app)
                .file_editor
                .as_ref()
                .and_then(|editor| editor.save_as.as_ref())
                .map(|save_as| save_as.input.read(app).value().to_string()),
            Some("/srv/notes.txt".to_owned())
        );

        let save_input = view
            .read(app)
            .file_editor
            .as_ref()
            .expect("editor")
            .save_as
            .as_ref()
            .expect("save as")
            .input
            .clone();
        save_input.update(app, |state, cx| state.set_value("/srv/", window, cx));
        window.render_frame(app);
        window.click("editor-save-as-confirm", app);
        window.render_frame(app);
        let error = view
            .read(app)
            .file_editor
            .as_ref()
            .and_then(|editor| editor.save_as.as_ref())
            .and_then(|save_as| save_as.error.clone());
        assert_eq!(error.as_deref(), Some("请输入完整的远端文件路径"));

        save_input.update(app, |state, cx| {
            state.set_value("/srv/notes-copy.txt", window, cx)
        });
        window.render_frame(app);
        window.click("editor-save-as-confirm", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .file_editor
                .as_ref()
                .expect("editor")
                .save_as
                .as_ref()
                .expect("save as")
                .saving
        );
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            view.read(app)
                .file_editor
                .as_ref()
                .and_then(|editor| editor.save_as.as_ref())
                .is_some_and(|save_as| {
                    !save_as.saving
                        && save_as
                            .error
                            .as_deref()
                            .unwrap_or_default()
                            .contains("另存为失败")
                })
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "save-as failure timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("editor-save-as-error").is_some());
        let error = view
            .read(app)
            .file_editor
            .as_ref()
            .and_then(|editor| editor.save_as.as_ref())
            .and_then(|save_as| save_as.error.clone())
            .unwrap_or_default();
        assert!(error.contains("SSH_HOST_KEY_UNKNOWN"), "{error}");

        window.click("editor-save-as-cancel", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .file_editor
                .as_ref()
                .expect("editor")
                .save_as
                .is_none()
        );
        assert!(window.try_find("editor-save-as-input").is_none());
    });
}

#[gpui_kit::test]
fn files_actions_create_folder_rename_and_delete_report_remote_errors(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = RuntimePaths::for_data_dir(temp.path());
    let runtime = NativeRuntime::open(paths).expect("runtime");
    let created = runtime
        .create_node_blocking(MachineInput {
            name: Some("File Ops Node".to_owned()),
            host: Some("127.0.0.1".to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("secret")),
            ..MachineInput::default()
        })
        .expect("create node");
    let node_id = created.id.to_string();
    runtime
        .record_status_blocking(
            &node_id,
            MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(1),
                latency_ms: Some(12),
                refresh_error: None,
            },
        )
        .expect("record online");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            shell.file_browser = Some(FileBrowser {
                node_id: node_id.clone(),
                node_name: "File Ops Node".to_owned(),
                path: "/srv".to_owned(),
                parent: Some("/".to_owned()),
                entries: vec![
                    SftpEntry {
                        name: "logs".to_owned(),
                        path: "/srv/logs".to_owned(),
                        is_dir: true,
                        is_symlink: false,
                        size: 0,
                        modified_ms: Some(1_700_000_000_000),
                        permissions: Some(0o755),
                    },
                    SftpEntry {
                        name: "notes.txt".to_owned(),
                        path: "/srv/notes.txt".to_owned(),
                        is_dir: false,
                        is_symlink: false,
                        size: 5,
                        modified_ms: Some(1_700_000_000_000),
                        permissions: Some(0o644),
                    },
                ],
                loading: false,
                error: None,
                status: None,
                busy: None,
                uploads: Vec::new(),
                next_upload_id: 1,
                active_upload: None,
                file_action: None,
                clipboard: None,
                sort: FileSort::Name,
                bookmarks: Vec::new(),
                recent_directories: Vec::new(),
                navigation_loaded: false,
            });
            shell.model.select_section(AppSection::Files);
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("files-new-folder").is_some());
        assert!(window.try_find("file-download-dir-logs").is_some());

        window.click("files-new-folder", app);
        window.render_frame(app);
        assert!(window.try_find("file-new-folder-input").is_some());
        let input = action_input(app, &view, true);
        input.update(app, |state, cx| state.set_value("bad/name", window, cx));
        window.render_frame(app);
        window.click("file-new-folder-confirm", app);
        window.render_frame(app);
        let browser = view.read(app).file_browser.as_ref().expect("browser");
        let Some(FileAction::NewFolder { error, busy, .. }) = browser.file_action.as_ref() else {
            panic!("expected new folder action");
        };
        assert!(!*busy);
        assert!(
            error.as_deref().unwrap_or_default().contains("名称无效"),
            "{error:?}"
        );
        window.click("file-new-folder-cancel", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .file_browser
                .as_ref()
                .expect("browser")
                .file_action
                .is_none()
        );
    });

    cx.update(|window, app| {
        window.click("files-new-folder", app);
        window.render_frame(app);
        let input = action_input(app, &view, true);
        input.update(app, |state, cx| state.set_value("newdir", window, cx));
        window.render_frame(app);
        window.click("file-new-folder-confirm", app);
        window.render_frame(app);
    });
    wait_for_action_error(cx, &view);
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("file-action-error").is_some());
        let browser = view.read(app).file_browser.as_ref().expect("browser");
        let Some(FileAction::NewFolder { error, busy, .. }) = browser.file_action.as_ref() else {
            panic!("expected new folder action");
        };
        assert!(!*busy);
        assert!(
            error
                .as_deref()
                .unwrap_or_default()
                .contains("SSH_HOST_KEY_UNKNOWN"),
            "{error:?}"
        );
        window.click("file-new-folder-cancel", app);
        window.render_frame(app);
    });

    cx.update(|window, app| {
        window.click("file-rename-notes.txt", app);
        window.render_frame(app);
        assert!(window.try_find("file-rename-input").is_some());
        assert_eq!(
            action_input(app, &view, false)
                .read(app)
                .value()
                .to_string(),
            "notes.txt"
        );
        let input = action_input(app, &view, false);
        input.update(app, |state, cx| state.set_value("renamed.txt", window, cx));
        window.render_frame(app);
        window.click("file-rename-confirm", app);
        window.render_frame(app);
    });
    wait_for_action_error(cx, &view);
    cx.update(|window, app| {
        window.render_frame(app);
        let browser = view.read(app).file_browser.as_ref().expect("browser");
        let Some(FileAction::Rename { error, busy, .. }) = browser.file_action.as_ref() else {
            panic!("expected rename action");
        };
        assert!(!*busy);
        assert!(
            error
                .as_deref()
                .unwrap_or_default()
                .contains("SSH_HOST_KEY_UNKNOWN"),
            "{error:?}"
        );
        window.click("file-rename-cancel", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .file_browser
                .as_ref()
                .expect("browser")
                .file_action
                .is_none()
        );
    });

    cx.update(|window, app| {
        window.click("file-permissions-notes.txt", app);
        window.render_frame(app);
        assert!(window.try_find("file-permissions-input").is_some());
        let input = permissions_input(app, &view);
        assert_eq!(input.read(app).value().as_ref(), "0644");
        input.update(app, |state, cx| state.set_value("9999", window, cx));
        window.render_frame(app);
        window.click("file-permissions-confirm", app);
        window.render_frame(app);
        let browser = view.read(app).file_browser.as_ref().expect("browser");
        let Some(FileAction::Permissions { error, busy, .. }) = browser.file_action.as_ref() else {
            panic!("expected permissions action");
        };
        assert!(!*busy);
        assert!(
            error
                .as_deref()
                .unwrap_or_default()
                .contains("权限模式无效")
        );
        input.update(app, |state, cx| state.set_value("0600", window, cx));
        window.render_frame(app);
        window.click("file-permissions-confirm", app);
        window.render_frame(app);
    });
    wait_for_action_error(cx, &view);
    cx.update(|window, app| {
        window.render_frame(app);
        let browser = view.read(app).file_browser.as_ref().expect("browser");
        let Some(FileAction::Permissions { error, busy, .. }) = browser.file_action.as_ref() else {
            panic!("expected permissions action");
        };
        assert!(!*busy);
        assert!(
            error
                .as_deref()
                .unwrap_or_default()
                .contains("SSH_HOST_KEY_UNKNOWN"),
            "{error:?}"
        );
        window.click("file-permissions-cancel", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .file_browser
                .as_ref()
                .expect("browser")
                .file_action
                .is_none()
        );
    });

    cx.update(|window, app| {
        window.click("file-delete-logs", app);
        window.render_frame(app);
        assert!(window.try_find("file-delete-confirm").is_some());
        window.click("file-delete-confirm", app);
        window.render_frame(app);
    });
    wait_for_action_error(cx, &view);
    cx.update(|window, app| {
        window.render_frame(app);
        let browser = view.read(app).file_browser.as_ref().expect("browser");
        let Some(FileAction::Delete { error, busy, .. }) = browser.file_action.as_ref() else {
            panic!("expected delete action");
        };
        assert!(!*busy);
        assert!(
            error
                .as_deref()
                .unwrap_or_default()
                .contains("SSH_HOST_KEY_UNKNOWN"),
            "{error:?}"
        );
        window.click("file-delete-cancel", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .file_browser
                .as_ref()
                .expect("browser")
                .file_action
                .is_none()
        );
    });

    cx.update(|window, app| {
        window.click("file-copy-notes.txt", app);
        window.render_frame(app);
        let browser = view.read(app).file_browser.as_ref().expect("browser");
        let clipboard = browser.clipboard.as_ref().expect("clipboard");
        assert_eq!(clipboard.mode, FileClipboardMode::Copy);
        assert_eq!(clipboard.source.name, "notes.txt");
        assert!(window.try_find("file-paste").is_some());
        window.click("file-paste", app);
        window.render_frame(app);
    });
    wait_for_clipboard_idle(cx, &view);
    cx.update(|window, app| {
        window.render_frame(app);
        let browser = view.read(app).file_browser.as_ref().expect("browser");
        assert!(
            browser
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("SSH_HOST_KEY_UNKNOWN")
        );
        assert!(browser.clipboard.is_some());
        window.click("file-clipboard-clear", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .file_browser
                .as_ref()
                .expect("browser")
                .clipboard
                .is_none()
        );

        window.click("file-cut-notes.txt", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app)
                .file_browser
                .as_ref()
                .and_then(|browser| browser.clipboard.as_ref())
                .map(|clipboard| clipboard.mode),
            Some(FileClipboardMode::Cut)
        );
        window.click("file-paste", app);
        window.render_frame(app);
        let browser = view.read(app).file_browser.as_ref().expect("browser");
        assert_eq!(browser.status.as_deref(), Some("项目已在当前目录"));
        assert!(browser.clipboard.is_some());
        window.click("file-clipboard-clear", app);
        window.render_frame(app);
    });
}

fn action_input(
    app: &gpui_kit::App,
    view: &gpui_kit::Entity<OrbitShell>,
    new_folder: bool,
) -> gpui_kit::Entity<gpui_kit::component::input::InputState> {
    let browser = view.read(app).file_browser.as_ref().expect("browser");
    match (&browser.file_action, new_folder) {
        (Some(FileAction::NewFolder { input, .. }), true) => input.clone(),
        (Some(FileAction::Rename { input, .. }), false) => input.clone(),
        _ => panic!("unexpected file action"),
    }
}

fn permissions_input(
    app: &gpui_kit::App,
    view: &gpui_kit::Entity<OrbitShell>,
) -> gpui_kit::Entity<gpui_kit::component::input::InputState> {
    match view
        .read(app)
        .file_browser
        .as_ref()
        .and_then(|browser| browser.file_action.as_ref())
    {
        Some(FileAction::Permissions { input, .. }) => input.clone(),
        _ => panic!("unexpected permissions action"),
    }
}

fn wait_for_action_error(
    cx: &mut gpui_kit::VisualTestContext,
    view: &gpui_kit::Entity<OrbitShell>,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            let browser = view.read(app).file_browser.as_ref();
            browser
                .and_then(|browser| browser.file_action.as_ref())
                .is_some_and(|action| match action {
                    FileAction::NewFolder { error, busy, .. }
                    | FileAction::Rename { error, busy, .. }
                    | FileAction::Permissions { error, busy, .. }
                    | FileAction::Delete { error, busy, .. } => !*busy && error.is_some(),
                })
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "file action error state timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for_clipboard_idle(
    cx: &mut gpui_kit::VisualTestContext,
    view: &gpui_kit::Entity<OrbitShell>,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            view.read(app)
                .file_browser
                .as_ref()
                .and_then(|browser| {
                    browser
                        .clipboard
                        .as_ref()
                        .map(|clipboard| (!clipboard.busy, browser.error.is_some()))
                })
                .is_some_and(|(idle, failed)| idle && failed)
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "file clipboard paste state timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui_kit::test]
fn system_view_shows_preview_in_demo_and_reports_host_key_gate_in_runtime(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);

    {
        let (demo_view, demo_cx) = cx.add_window_view(|_, _| OrbitShell::new());
        demo_cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-system", app);
            window.render_frame(app);
            assert_eq!(demo_view.read(app).model.active_section, AppSection::System);
            assert!(window.try_find("system-preview").is_some());
            assert!(demo_view.read(app).system_state.is_none());
        });
    }

    let temp = tempfile::tempdir().expect("tempdir");
    let paths = RuntimePaths::for_data_dir(temp.path());
    let runtime = NativeRuntime::open(paths).expect("runtime");
    let created = runtime
        .create_node_blocking(MachineInput {
            name: Some("System Node".to_owned()),
            host: Some("127.0.0.1".to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("secret")),
            ..MachineInput::default()
        })
        .expect("create node");
    let node_id = created.id.to_string();
    runtime
        .record_status_blocking(
            &node_id,
            MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(1),
                latency_ms: Some(12),
                refresh_error: None,
            },
        )
        .expect("record online");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-system", app);
        window.render_frame(app);
        assert!(view.read(app).system_state.is_some());
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            view.read(app)
                .system_state
                .as_ref()
                .and_then(|state| state.error.as_ref())
                .is_some()
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "system inventory error state timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        let shell = view.read(app);
        let state = shell.system_state.as_ref().expect("system state");
        assert!(
            state
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("SSH_HOST_KEY_UNKNOWN"),
            "{:?}",
            state.error
        );
        assert!(state.inventory.is_none());
        assert!(window.try_find("system-retry").is_some());
        assert!(window.try_find("system-dashboard").is_none());
    });

    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            shell.system_state = Some(SystemState {
                node_id: node_id.clone(),
                node_name: "System Node".to_owned(),
                loading: false,
                error: None,
                inventory: Some(SystemInventory {
                    hostname: "system-node".to_owned(),
                    failed_units: vec![
                        "nginx.service loaded failed failed A high performance web server"
                            .to_owned(),
                    ],
                    containers: vec![ContainerInfo {
                        name: "gateway-proxy".to_owned(),
                        image: "nginx:1.27".to_owned(),
                        status: "Up 18 days".to_owned(),
                    }],
                    ..SystemInventory::default()
                }),
            });
            shell.model.select_section(AppSection::System);
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("system-restart-nginx.service").is_some());
        assert!(
            window
                .try_find("system-container-stop-gateway-proxy")
                .is_some()
        );
        window.click("system-restart-nginx.service", app);
        window.render_frame(app);
        assert!(window.try_find("system-action-dialog").is_some());
        window.click("system-action-confirm", app);
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            view.read(app).system_action.as_ref().is_some_and(|action| {
                !action.busy
                    && action
                        .error
                        .as_deref()
                        .unwrap_or_default()
                        .contains("SSH_HOST_KEY_UNKNOWN")
            })
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "system operation error timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("system-action-error").is_some());
        window.click("system-action-cancel", app);
        window.render_frame(app);
        assert!(view.read(app).system_action.is_none());
    });
}

#[gpui_kit::test]
fn locked_workspace_rejects_wrong_password_then_unlocks_real_nodes(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = RuntimePaths::for_data_dir(temp.path());
    let runtime = NativeRuntime::open(paths.clone()).expect("runtime");
    let created = runtime
        .create_node_blocking(MachineInput {
            name: Some("Locked SQLite Node".to_owned()),
            host: Some("10.9.8.7".to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("secret")),
            ..MachineInput::default()
        })
        .expect("create node");
    let expected_id = format!("node-{}", created.id);
    drop(runtime);

    let key = read_key_file(&paths.key_file)
        .expect("read key")
        .expect("key file");
    let vault = VaultEnvelope::wrap(&key, "correct-password").expect("vault");
    let password_hash = hash_password_scrypt("correct-password").expect("hash");
    let mut storage = Storage::open(&paths.database).expect("storage");
    storage
        .replace_security_sections(Some(&password_hash), Some(&vault))
        .expect("lock workspace");
    drop(storage);

    let locked = NativeRuntime::open(paths).expect("locked runtime");
    assert_eq!(
        locked.status().expect("status"),
        RuntimeStatus::Locked {
            has_password: true,
            has_vault: true
        }
    );
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(locked, window, cx));

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("workspace-password").is_some());
        assert!(window.try_find("unlock-workspace").is_some());
        assert!(window.try_find(expected_id.clone()).is_none());
        assert_eq!(
            view.read(app).runtime_status(),
            Some(RuntimeStatus::Locked {
                has_password: true,
                has_vault: true
            })
        );

        let input = view
            .read(app)
            .password_input
            .clone()
            .expect("password input");
        input.update(app, |input, cx| {
            input.set_value("wrong-password", window, cx);
        });
        window.render_frame(app);
        window.click("unlock-workspace", app);
        window.render_frame(app);
        assert!(
            window.try_find("unlock-error").is_some(),
            "unlock_error={:?} input={:?} status={:?}",
            view.read(app).unlock_error,
            input.read(app).value(),
            view.read(app).runtime_status()
        );
        assert!(view.read(app).runtime_status().expect("status").is_locked());

        input.update(app, |input, cx| {
            input.set_value("correct-password", window, cx);
        });
        window.render_frame(app);
        window.click("unlock-workspace", app);
        window.render_frame(app);
        assert!(window.try_find("unlock-error").is_none());
        assert!(window.try_find(expected_id.clone()).is_some());
        assert_eq!(
            view.read(app).runtime_status(),
            Some(RuntimeStatus::Open { has_password: true })
        );
    });
}

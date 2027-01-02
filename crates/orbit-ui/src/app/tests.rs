use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::terminal::TerminalContextMenu;
use super::{
    AuthMethodChoice, FileAction, FileBrowser, FileClipboardMode, FileSort, LiveTerminal,
    LocalTerminalProfile, OrbitShell, SystemState, TerminalAuthPromptUi, TerminalKind,
    TerminalSelection, TerminalSplitAxis, TerminalStatus, TerminalThemeChoice, UploadProgress,
    UploadTask, UploadTaskStatus, load_terminal_layout, terminal_bytes_for_keystroke,
};
use crate::model::{AppSection, BrowserAction};
use gpui_kit::TestAppContext;
use gpui_kit::test::{TestInput, TestWindowExt as _};
use gpui_kit::{
    Bounds, ClipboardItem, InputHandler as _, KeyDownEvent, Keystroke, Modifiers, ScrollDelta,
    point, px, size,
};
use orbit_ai::ChatRole;
use orbit_domain::{
    AuthMethod, MachineInput, MachineProtocol, MachineStatus, MachineStatusReport, SecretString,
};
use orbit_runtime::{
    ContainerInfo, FileRevision, HexPreview, LineEnding, LocalShellSpec, LocalUploadFile,
    NativeRuntime, RuntimeError, RuntimePaths, RuntimeStatus, SftpEntry, SyncMode,
    SyncProviderConfig, SyncProviderKind, SystemInventory, TerminalAuthPrompt,
    TerminalAuthPromptField, TextEncoding, TextFile, open_local_terminal_session,
};
use orbit_storage::Storage;
use orbit_storage::VaultEnvelope;
use orbit_storage::vault::{hash_password_scrypt, read_key_file};
use orbit_terminal::{
    OutputTriggerAction, OutputTriggerRule, OutputTriggerScope, TerminalConfig, TerminalEmulator,
    TerminalSize,
};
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
        assert!(window.try_find("intranet-dialog").is_none());

        window.click("toggle-status", app);
        window.render_frame(app);
        assert!(view.read(app).model.selected().unwrap().is_online());

        window.click("open-intranet", app);
        window.render_frame(app);
        assert!(window.try_find("intranet-dialog").is_some());
        assert!(window.try_find("intranet-url").is_some());
        window.click("intranet-open", app);
        window.render_frame(app);
        assert!(view.read(app).intranet_dialog.is_none());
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

#[test]
fn intranet_url_validation_rejects_unsafe_inputs() {
    assert!(super::fleet::validate_intranet_url("grafana:3000").is_ok());
    assert!(super::fleet::validate_intranet_url("http://10.0.0.8:8080").is_ok());
    assert!(super::fleet::validate_intranet_url("https://[::1]:8443").is_ok());
    assert!(super::fleet::validate_intranet_url("").is_err());
    assert!(super::fleet::validate_intranet_url("javascript:alert(1)").is_err());
    assert!(super::fleet::validate_intranet_url("file:///etc/passwd").is_err());
    assert!(super::fleet::validate_intranet_url("hello world").is_err());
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
        assert!(window.try_find("snippet-group-input").is_some());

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
            let group = shell.snippet_group_input.clone().expect("group input");
            name.update(cx, |state, cx| state.set_value("看负载", window, cx));
            command.update(cx, |state, cx| state.set_value("uptime", window, cx));
            group.update(cx, |state, cx| state.set_value("诊断", window, cx));
        });
        window.click("snippet-save", app);
        window.render_frame(app);
        assert!(view.read(app).snippets.iter().any(|snippet| {
            snippet.name == "看负载" && snippet.command == "uptime" && snippet.group == "诊断"
        }));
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
                .any(|snippet| snippet.command == "uptime -p" && snippet.group == "诊断")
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
        group: "系统".to_owned(),
    };
    assert!(super::snippets::snippet_matches_query(&snippet, ""));
    assert!(super::snippets::snippet_matches_query(&snippet, "磁盘"));
    assert!(super::snippets::snippet_matches_query(&snippet, "df"));
    assert!(super::snippets::snippet_matches_query(&snippet, "系统"));
    assert!(!super::snippets::snippet_matches_query(&snippet, "uptime"));
}

#[test]
fn snippet_variables_parse_defaults_and_expand_safely() {
    let command = "curl {{url:http://127.0.0.1:8080}}/{{path}} '{{.Names}}'";
    let variables = super::snippets::parse_snippet_variables(command);
    assert_eq!(
        variables,
        vec![
            super::snippets::SnippetVariable {
                name: "url".to_owned(),
                default: "http://127.0.0.1:8080".to_owned(),
            },
            super::snippets::SnippetVariable {
                name: "path".to_owned(),
                default: String::new(),
            },
        ]
    );
    assert_eq!(
        super::snippets::expand_snippet_command(
            command,
            &[
                ("url".to_owned(), "https://api.example".to_owned()),
                ("path".to_owned(), "health".to_owned()),
            ],
        ),
        "curl https://api.example/health '{{.Names}}'"
    );
}

#[gpui_kit::test]
fn snippet_variable_dialog_substitutes_and_rechecks_danger(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-snippets", app);
        window.render_frame(app);
        view.update(app, |shell, cx| {
            let name = shell.snippet_name_input.clone().expect("name input");
            let command = shell.snippet_command_input.clone().expect("command input");
            command.update(cx, |state, cx| {
                state.set_value("echo {{target:world}}", window, cx)
            });
            name.update(cx, |state, cx| state.set_value("变量测试", window, cx));
        });
        window.click("snippet-save", app);
        window.render_frame(app);

        window.click("snippet-fill-4", app);
        window.render_frame(app);
        assert!(window.try_find("snippet-variable-dialog").is_some());
        let input = view
            .read(app)
            .snippet_variable_dialog
            .as_ref()
            .expect("variable dialog")
            .inputs[0]
            .input
            .clone();
        input.update(app, |state, cx| state.set_value("orbit", window, cx));
        window.click("snippet-variable-submit", app);
        window.render_frame(app);
        assert!(view.read(app).snippet_variable_dialog.is_none());
        assert_eq!(
            app.read_from_clipboard().and_then(|item| item.text()),
            Some("echo orbit".to_owned())
        );

        window.click("snippet-run-4", app);
        window.render_frame(app);
        let input = view
            .read(app)
            .snippet_variable_dialog
            .as_ref()
            .expect("variable dialog")
            .inputs[0]
            .input
            .clone();
        input.update(app, |state, cx| {
            state.set_value("x; rm -rf /tmp/orbit", window, cx)
        });
        window.click("snippet-variable-submit", app);
        window.render_frame(app);
        assert!(window.try_find("snippet-variable-dialog").is_some());
        assert!(window.try_find("snippet-variable-error").is_some());
        assert!(
            view.read(app)
                .snippet_variable_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.danger_armed)
        );
        window.click("snippet-variable-submit", app);
        window.render_frame(app);
        assert!(view.read(app).snippet_variable_dialog.is_none());
    });
}

#[test]
fn terminal_hyperlink_uses_only_safe_web_schemes() {
    let mut emulator = TerminalEmulator::new(TerminalConfig {
        size: TerminalSize::new(40, 4).expect("size"),
        scrollback: 100,
    })
    .expect("emulator");
    emulator.feed(
        b"\x1b]8;;https://example.com/status\x1b\\status\x1b]8;;\x1b\\ \x1b]8;;file:///etc/passwd\x1b\\file\x1b]8;;\x1b\\",
    );
    let snapshot = emulator.snapshot();
    assert_eq!(
        super::terminal::terminal_hyperlink_from_snapshot(&snapshot, 0, 0).as_deref(),
        Some("https://example.com/status")
    );
    assert!(super::terminal::terminal_hyperlink_from_snapshot(&snapshot, 0, 7).is_none());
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
                kind: TerminalKind::Ssh,
                emulator,
                snapshot,
                scroll_remainder: 0.,
                session: None,
                telnet_session: None,
                local_session: None,
                local_spec: None,
                status: TerminalStatus::Connected,
                focus,
                grid_bounds: Default::default(),
                selection: None,
                search: None,
                command_drawer_open: false,
                pending_commands: Vec::new(),
                output_log: "hello log\nsecond line\n".to_owned(),
                output_log_chars: "hello log\nsecond line\n".chars().count(),
                output_log_truncated: false,
                output_tail: String::new(),
                sensitive_prompt_active: false,
                auth_prompt: None,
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
fn terminal_split_workspace_supports_four_panes_broadcast_detach_and_scoped_ids(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            for (id, name) in [
                (101, "split-one"),
                (102, "split-two"),
                (103, "split-three"),
                (104, "split-four"),
            ] {
                shell.terminal_tabs.push(terminal_trigger_test_tab(
                    id,
                    &format!("local-{id}"),
                    name,
                    TerminalKind::Local,
                    cx.focus_handle(),
                ));
            }
            shell.active_terminal = Some(101);
            shell.model.select_section(AppSection::Terminal);
            cx.notify();
        });
        window.render_frame(app);

        window.click("terminal-split-horizontal", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            assert_eq!(
                shell.terminal_layout.split_axis,
                TerminalSplitAxis::Horizontal
            );
            assert_eq!(shell.terminal_layout.split_tabs, vec![101, 102]);
            assert_eq!(shell.active_terminal, Some(102));
        }
        assert_eq!(window.find_all("terminal-pane-101").len(), 1);
        assert_eq!(window.find_all("terminal-pane-102").len(), 1);
        assert!(window.find_all("terminal-copy-screen").is_empty());
        assert!(window.find_all("close-terminal-session").is_empty());
        assert_eq!(window.find_all("close-terminal-session-101").len(), 1);
        assert_eq!(window.find_all("close-terminal-session-102").len(), 1);
        assert_eq!(window.find_all("terminal-search-open-102").len(), 1);
        window.click("terminal-search-open-101", app);
        window.render_frame(app);
        window.click("terminal-search-open-102", app);
        window.render_frame(app);
        assert!(window.find_all("terminal-search-input").is_empty());
        assert_eq!(window.find_all("terminal-search-input-101").len(), 1);
        assert_eq!(window.find_all("terminal-search-input-102").len(), 1);
        window.click("terminal-search-close-101", app);
        window.click("terminal-search-close-102", app);
        window.render_frame(app);
        window.click("terminal-command-drawer-toggle-101", app);
        window.render_frame(app);
        window.click("terminal-command-drawer-toggle-102", app);
        window.render_frame(app);
        assert!(window.find_all("terminal-command-drawer").is_empty());
        assert_eq!(window.find_all("terminal-command-drawer-101").len(), 1);
        assert_eq!(window.find_all("terminal-command-drawer-102").len(), 1);
        window.click("terminal-command-drawer-close-101", app);
        window.click("terminal-command-drawer-close-102", app);
        window.render_frame(app);

        window.click("terminal-split-horizontal", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app).terminal_layout.split_tabs,
            vec![101, 102, 103]
        );

        window.click("terminal-split-horizontal", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app).terminal_layout.split_tabs,
            vec![101, 102, 103, 104]
        );
        assert_eq!(window.find_all("terminal-pane-104").len(), 1);
        assert_eq!(window.find_all("terminal-detach-pane-104").len(), 1);

        window.click("terminal-split-horizontal", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app).terminal_layout.split_tabs,
            vec![101, 102, 103, 104]
        );
        assert!(view.read(app).model.activity.contains("最多支持 4 个"));

        window.click("terminal-split-vertical", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app).terminal_layout.split_axis,
            TerminalSplitAxis::Vertical
        );
        assert_eq!(view.read(app).terminal_layout.split_tabs.len(), 4);

        window.click("terminal-broadcast-toggle", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_layout.broadcast_input);
        view.update(app, |shell, cx| {
            for tab in &mut shell.terminal_tabs {
                tab.pending_commands.clear();
            }
            shell.send_terminal_input(104, b"echo broadcast\r".to_vec());
            for tab in &shell.terminal_tabs {
                assert_eq!(tab.pending_commands, vec!["echo broadcast\r".to_owned()]);
            }
            cx.notify();
        });

        window.click("terminal-detach-pane-104", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app).terminal_layout.split_tabs,
            vec![101, 102, 103]
        );
        assert_eq!(view.read(app).terminal_tabs.len(), 4);
        assert_eq!(view.read(app).active_terminal, Some(101));
        assert_eq!(window.find_all("terminal-pane-104").len(), 0);
        assert!(window.try_find("terminal-tab-local-104").is_some());

        window.click("terminal-split-close", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_layout.split_tabs.is_empty());

        let order = view
            .read(app)
            .terminal_tabs
            .iter()
            .map(|tab| tab.id)
            .collect::<Vec<_>>();
        let move_right = KeyDownEvent {
            keystroke: stroke(
                "right",
                None,
                Modifiers {
                    alt: true,
                    shift: true,
                    ..Default::default()
                },
            ),
            is_held: false,
            prefer_character_input: false,
        };
        view.update(app, |shell, cx| shell.handle_terminal_key(&move_right, cx));
        assert_eq!(
            view.read(app)
                .terminal_tabs
                .iter()
                .map(|tab| tab.id)
                .collect::<Vec<_>>(),
            vec![order[1], order[0], order[2], order[3]]
        );
        window.drag_to("terminal-tab-local-104", "terminal-tab-local-102", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app)
                .terminal_tabs
                .iter()
                .map(|tab| tab.id)
                .collect::<Vec<_>>(),
            vec![104, 102, 101, 103]
        );
        window.drag_to("terminal-tab-local-101", "terminal-tab-drop-end", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app)
                .terminal_tabs
                .iter()
                .map(|tab| tab.id)
                .collect::<Vec<_>>(),
            vec![104, 102, 103, 101]
        );
    });
}

#[gpui_kit::test]
fn terminal_tab_layout_theme_choices_and_settings_persist(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = RuntimePaths::for_data_dir(temp.path());
    let runtime = NativeRuntime::open(paths.clone()).expect("runtime");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            shell.terminal_tabs.push(terminal_trigger_test_tab(
                201,
                "local-201",
                "vertical-one",
                TerminalKind::Local,
                cx.focus_handle(),
            ));
            shell.terminal_tabs.push(terminal_trigger_test_tab(
                202,
                "local-202",
                "vertical-two",
                TerminalKind::Local,
                cx.focus_handle(),
            ));
            shell.active_terminal = Some(202);
            shell.model.select_section(AppSection::Terminal);
            cx.notify();
        });
        window.render_frame(app);

        window.click("terminal-tabbar-vertical", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_layout.tabbar_vertical);
        assert!(window.try_find("terminal-vertical-tabbar").is_some());
        assert!(window.try_find("terminal-tab-list").is_some());
        assert_eq!(window.find_all("terminal-tab-local-201").len(), 1);

        window.click("terminal-tabbar-collapse", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_layout.tabbar_collapsed);
        assert!(window.try_find("terminal-tabbar-collapsed").is_some());
        assert_eq!(window.find_all("terminal-tab-dot-local-201").len(), 1);
        assert!(window.try_find("terminal-tabbar-expand").is_some());

        window.click("terminal-tabbar-expand", app);
        window.render_frame(app);
        assert!(!view.read(app).terminal_layout.tabbar_collapsed);
        assert!(window.try_find("terminal-vertical-tabbar").is_some());

        window.click("terminal-broadcast-toggle", app);
        window.click("terminal-tabbar-collapse", app);
        window.render_frame(app);
        window.click("open-settings", app);
        window.render_frame(app);
        window.click("settings-terminal-theme-nord", app);
        window.click("settings-terminal-theme-solarized-light", app);
        window.render_frame(app);
        let shell = view.read(app);
        assert_eq!(
            shell.terminal_layout.theme,
            TerminalThemeChoice::SolarizedLight
        );
        assert_ne!(
            TerminalThemeChoice::Orbit.palette().background,
            TerminalThemeChoice::SolarizedLight.palette().background
        );
        assert_ne!(
            TerminalThemeChoice::Dracula.palette().ansi[1],
            TerminalThemeChoice::GruvboxDark.palette().ansi[1]
        );
        window.click("settings-done", app);
        window.render_frame(app);
    });

    let reopened = NativeRuntime::open(paths).expect("reopen");
    let layout = load_terminal_layout(&reopened);
    assert!(layout.broadcast_input);
    assert!(layout.tabbar_vertical);
    assert!(layout.tabbar_collapsed);
    assert_eq!(layout.theme, TerminalThemeChoice::SolarizedLight);
    assert_eq!(
        TerminalThemeChoice::parse(" Nord "),
        Some(TerminalThemeChoice::Nord)
    );
    assert_eq!(TerminalThemeChoice::parse("missing"), None);
}

#[gpui_kit::test]
fn terminal_recording_never_writes_in_preview_and_stops_cleanly(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            shell.terminal_tabs.push(terminal_trigger_test_tab(
                301,
                "local-301",
                "recording-preview",
                TerminalKind::Local,
                cx.focus_handle(),
            ));
            shell.active_terminal = Some(301);
            shell.toggle_terminal_recording(301, cx);
            assert!(shell.terminal_layout.recordings.is_empty());
            assert!(shell.model.activity.contains("预览模式"));
        });
        window.render_frame(app);
    });
}

#[cfg(unix)]
#[gpui_kit::test]
fn terminal_recording_captures_sanitized_local_output_and_closes_file(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = RuntimePaths::for_data_dir(temp.path());
    let data_dir = paths.data_dir.clone();
    let runtime = NativeRuntime::open(paths).expect("runtime");
    let session = open_local_terminal_session(LocalShellSpec::new("/bin/sh"), 80, 12)
        .expect("local terminal");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));
    let recording_path = cx.update(|window, app| {
        view.update(app, |shell, cx| {
            let mut live = terminal_trigger_test_tab(
                401,
                "local-401",
                "recording-local",
                TerminalKind::Local,
                cx.focus_handle(),
            );
            live.local_session = Some(session);
            live.local_spec = Some(LocalShellSpec::new("/bin/sh"));
            live.session_generation = 1;
            shell.terminal_tabs.push(live);
            shell.active_terminal = Some(401);
            shell.model.select_section(AppSection::Terminal);
            shell.toggle_terminal_recording(401, cx);
            cx.notify();
        });
        window.render_frame(app);
        let recording = view
            .read(app)
            .terminal_layout
            .recordings
            .get(&401)
            .expect("recording");
        (recording.path.clone(), recording.cast_path.clone())
    });
    let (recording_path, cast_path) = recording_path;
    let recording_dir = data_dir.join("terminal-recordings");
    assert!(recording_path.starts_with(&recording_dir));
    assert!(cast_path.starts_with(&recording_dir));

    cx.update(|_, app| {
        view.update(app, |shell, cx| {
            assert!(shell.terminal_tabs[0].send_input(b"printf 'record-me\\n'\r".to_vec()));
            cx.notify();
        });
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        cx.executor().advance_clock(Duration::from_millis(40));
        cx.run_until_parked();
        let captured = cx.update(|_, app| {
            view.update(app, |shell, cx| {
                shell.pump_terminal_events(401, 1, cx);
            });
            let shell = view.read(app);
            shell
                .terminal_tabs
                .first()
                .is_some_and(|tab| tab.output_log.contains("record-me"))
                && shell
                    .terminal_layout
                    .recordings
                    .get(&401)
                    .is_some_and(|recording| {
                        recording.bytes_written > 0 && recording.cast_events > 0
                    })
        });
        if captured {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "local terminal recording did not capture output"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    cx.update(|_, app| {
        view.update(app, |shell, cx| {
            shell.toggle_terminal_recording(401, cx);
            assert!(!shell.terminal_layout.recordings.contains_key(&401));
        });
    });
    let recorded = std::fs::read_to_string(&recording_path).expect("recorded output");
    assert!(recorded.contains("record-me"));
    let cast = std::fs::read_to_string(&cast_path).expect("asciicast recording");
    let mut lines = cast.lines();
    let header: serde_json::Value =
        serde_json::from_str(lines.next().expect("asciicast header")).expect("header JSON");
    assert_eq!(header["version"], 2);
    assert_eq!(header["width"], 80);
    assert_eq!(header["height"], 12);
    assert!(
        lines
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .any(|event| {
                event[0].is_number()
                    && event[1] == "o"
                    && event[2]
                        .as_str()
                        .is_some_and(|text| text.contains("record-me"))
            })
    );
}

#[gpui_kit::test]
fn terminal_replay_dialog_loads_asciicast_plays_resizes_restarts_and_closes(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let cast_path = temp.path().join("capture.cast");
    fs::write(
        &cast_path,
        concat!(
            "{\"version\":2,\"width\":24,\"height\":4,\"title\":\"Replay Demo\"}\n",
            "[0.0,\"o\",\"\\u001b[32mfirst\\u001b[0m\"]\n",
            "[0.1,\"i\",\"must-not-run\"]\n",
            "[0.2,\"r\",\"32x5\"]\n",
            "[0.2,\"o\",\"\\r\\nsecond\"]\n"
        ),
    )
    .expect("write cast");
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-terminal", app);
        window.render_frame(app);
        assert!(window.try_find("terminal-recording-replay").is_some());
        window.click("terminal-recording-replay", app);
        window.render_frame(app);
        assert!(window.try_find("terminal-replay-dialog").is_some());
        assert!(window.try_find("terminal-replay-empty").is_some());
        assert!(window.try_find("terminal-replay-screen").is_none());

        window.click("terminal-replay-load", app);
        window.render_frame(app);
        assert!(window.try_find("terminal-replay-error").is_some());

        let path_input = view
            .read(app)
            .terminal_layout
            .replay
            .as_ref()
            .expect("replay")
            .path_input
            .clone();
        path_input.update(app, |state, cx| {
            state.set_value(cast_path.display().to_string(), window, cx);
        });
        window.click("terminal-replay-load", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .terminal_layout
                .replay
                .as_ref()
                .unwrap()
                .error
                .is_none()
        );
        assert!(window.try_find("terminal-replay-screen").is_some());
        assert!(window.try_find("terminal-replay-time").is_some());
        let flat = |shell: &OrbitShell| {
            shell
                .terminal_layout
                .replay
                .as_ref()
                .and_then(|replay| replay.player.as_ref())
                .map(|player| {
                    player
                        .snapshot()
                        .cells
                        .into_iter()
                        .map(|cell| cell.character)
                        .collect::<String>()
                })
                .unwrap_or_default()
        };
        assert!(flat(view.read(app)).contains("first"));

        window.click("terminal-replay-play", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .terminal_layout
                .replay
                .as_ref()
                .unwrap()
                .playing
        );
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        let finished = cx.update(|_, app| {
            view.read(app)
                .terminal_layout
                .replay
                .as_ref()
                .and_then(|replay| replay.player.as_ref())
                .is_some_and(orbit_terminal::AsciicastPlayer::is_finished)
        });
        if finished {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "asciicast playback did not finish"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        let shell = view.read(app);
        let replay = shell.terminal_layout.replay.as_ref().expect("replay");
        assert!(!replay.playing);
        let player = replay.player.as_ref().expect("player");
        let snapshot = player.snapshot();
        assert_eq!((snapshot.size.cols, snapshot.size.rows), (32, 5));
        assert!(
            snapshot
                .cells
                .into_iter()
                .map(|cell| cell.character)
                .collect::<String>()
                .contains("second")
        );
        assert!(shell.terminal_tabs.is_empty());

        window.click("terminal-replay-restart", app);
        window.render_frame(app);
        let replay = view.read(app).terminal_layout.replay.as_ref().unwrap();
        assert!(!replay.playing);
        assert_eq!(replay.player.as_ref().unwrap().position(), 0.0);
        assert!(window.try_find("terminal-replay-screen").is_some());

        window.click("terminal-replay-speed", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app)
                .terminal_layout
                .replay
                .as_ref()
                .unwrap()
                .speed_index,
            2
        );
        window.click("terminal-replay-close", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_layout.replay.is_none());
        assert!(window.try_find("terminal-replay-dialog").is_none());
    });
}

#[gpui_kit::test]
fn terminal_ime_preedit_commit_cancel_bounds_and_paste_use_active_session(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            shell.terminal_tabs.push(terminal_trigger_test_tab(
                501,
                "local-501",
                "ime-terminal",
                TerminalKind::Local,
                cx.focus_handle(),
            ));
            shell.active_terminal = Some(501);
            shell.model.select_section(AppSection::Terminal);
            cx.notify();
        });
        window.render_frame(app);
        window.click("terminal-surface", app);
        window.render_frame(app);

        let element_bounds = Bounds {
            origin: point(px(10.), px(20.)),
            size: size(px(400.), px(200.)),
        };
        {
            let mut input = TestInput::new(
                gpui_kit::ElementInputHandler::new(element_bounds, view.clone()),
                window,
            );
            input.compose_text(None, "zhong", Some(5..5), app);
            assert_eq!(input.marked_text_range(app), Some(0..5));
            assert_eq!(
                input.selected_text_range(app).expect("selection").range,
                5..5
            );
        }
        assert_eq!(view.read(app).terminal_layout.ime.text, "zhong");
        assert!(
            view.read(app)
                .terminal_tabs
                .first()
                .is_some_and(|tab| tab.pending_commands.is_empty())
        );
        assert!(window.try_find("terminal-ime-preedit").is_some());

        let mut bounds_handler = gpui_kit::ElementInputHandler::new(element_bounds, view.clone());
        let candidate = bounds_handler
            .bounds_for_range(0..5, window, app)
            .expect("IME candidate bounds");
        assert!(candidate.size.width > px(0.));
        assert!(candidate.size.height > px(0.));

        {
            let mut input = TestInput::new(
                gpui_kit::ElementInputHandler::new(element_bounds, view.clone()),
                window,
            );
            input.compose_text(Some(0..5), "中", Some(1..1), app);
            assert_eq!(view.read(app).terminal_layout.ime.text, "中");
            input.unmark_text(app);
        }
        {
            let shell = view.read(app);
            assert!(shell.terminal_layout.ime.text.is_empty());
            assert_eq!(
                shell.terminal_tabs[0].pending_commands,
                vec!["中".to_owned()]
            );
        }
        window.render_frame(app);
        assert!(window.try_find("terminal-ime-preedit").is_none());

        {
            let mut input = TestInput::new(
                gpui_kit::ElementInputHandler::new(element_bounds, view.clone()),
                window,
            );
            input.compose_text(None, "ni", Some(2..2), app);
            input.commit_text("你", app);
        }
        assert_eq!(
            view.read(app).terminal_tabs[0].pending_commands,
            vec!["中".to_owned(), "你".to_owned()]
        );

        {
            let mut input = TestInput::new(
                gpui_kit::ElementInputHandler::new(element_bounds, view.clone()),
                window,
            );
            input.compose_text(None, "hao", Some(3..3), app);
        }
        assert_eq!(view.read(app).terminal_layout.ime.text, "hao");
        let escape = KeyDownEvent {
            keystroke: stroke("escape", None, Modifiers::default()),
            is_held: false,
            prefer_character_input: false,
        };
        view.update(app, |shell, cx| shell.handle_terminal_key(&escape, cx));
        assert!(view.read(app).terminal_layout.ime.text.is_empty());
        assert_eq!(
            view.read(app).terminal_tabs[0].pending_commands,
            vec!["中".to_owned(), "你".to_owned()]
        );

        view.update(app, |shell, cx| {
            shell.terminal_tabs[0].pending_commands.clear();
            cx.notify();
        });
        window.input("abc", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app).terminal_tabs[0].pending_commands,
            vec!["a".to_owned(), "b".to_owned(), "c".to_owned()]
        );
        view.update(app, |shell, cx| {
            shell.terminal_tabs[0].pending_commands.clear();
            cx.notify();
        });

        view.update(app, |shell, cx| {
            shell.terminal_tabs[0].snapshot.bracketed_paste = true;
            cx.notify();
        });
        window.render_frame(app);
        let mut handler = gpui_kit::ElementInputHandler::new(element_bounds, view.clone());
        handler.paste(
            ClipboardItem::new_string("one\ntwo".to_owned()),
            window,
            app,
        );
        assert_eq!(
            view.read(app).terminal_tabs[0]
                .pending_commands
                .last()
                .map(String::as_str),
            Some("\x1b[200~one\rtwo\x1b[201~")
        );
    });
}

#[gpui_kit::test]
fn terminal_inline_images_render_in_place_and_stay_scoped_across_split_panes(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            let one_pixel_png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
            let mut iterm =
                terminal_trigger_test_tab(601, "local-601", "iterm-image", TerminalKind::Local, cx.focus_handle());
            iterm.emulator.feed(
                format!("\x1b]1337;File=inline=1;width=4;height=2:{one_pixel_png}\x1b\\")
                    .as_bytes(),
            );
            iterm.snapshot = iterm.emulator.snapshot();
            shell.terminal_tabs.push(iterm);

            let mut kitty =
                terminal_trigger_test_tab(602, "local-602", "kitty-image", TerminalKind::Local, cx.focus_handle());
            kitty.emulator.feed(b"\x1b_Gf=32,s=1,v=1,a=T,c=3,r=2;/wAA/w==\x1b\\");
            kitty.snapshot = kitty.emulator.snapshot();
            shell.terminal_tabs.push(kitty);
            shell.active_terminal = Some(602);
            shell.model.select_section(AppSection::Terminal);
            cx.notify();
        });
        window.render_frame(app);
        assert_eq!(window.find_all("terminal-image-1").len(), 1);
        assert!(
            window
                .find("terminal-image-1")
                .bounds()
                .size
                .width
                > px(0.)
        );
        assert_eq!(
            view.read(app)
                .terminal_layout
                .image_cache
                .borrow()
                .len(),
            1
        );

        window.click("terminal-split-horizontal", app);
        window.render_frame(app);
        assert!(window.find_all("terminal-image-1").is_empty());
        assert_eq!(window.find_all("terminal-image-1-601").len(), 1);
        assert_eq!(window.find_all("terminal-image-1-602").len(), 1);
        assert_eq!(
            view.read(app)
                .terminal_layout
                .image_cache
                .borrow()
                .len(),
            2
        );

        window.click("terminal-split-close", app);
        window.render_frame(app);
        assert_eq!(window.find_all("terminal-image-1").len(), 1);
    });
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
fn settings_mcp_preview_configures_rotates_token_and_never_listens(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    cx.update(|window, app| {
        window.render_frame(app);
        window.click("open-settings", app);
        window.render_frame(app);
        assert!(window.try_find("settings-dialog").is_some());
        assert!(window.try_find("mcp-enabled").is_some());
        assert!(window.try_find("mcp-access-observe").is_some());
        assert!(window.try_find("mcp-access-ask").is_some());
        assert!(window.try_find("mcp-access-all").is_some());
        assert!(window.try_find("mcp-port-input").is_some());
        assert!(window.try_find("mcp-save").is_some());
        assert!(window.try_find("mcp-start").is_some());
        assert!(window.try_find("mcp-stop").is_some());
        assert!(window.try_find("mcp-token-copy").is_some());
        assert!(window.try_find("mcp-host-edge-gateway-01").is_some());
        assert!(view.read(app).mcp_settings.preview);
        assert!(!view.read(app).mcp_settings.running);
        let initial_token = view.read(app).mcp_settings.config.token.clone();

        view.update(app, |shell, cx| {
            shell.toggle_mcp_enabled(cx);
            shell.set_mcp_access_level(orbit_runtime::McpAccessLevel::Ask, cx);
            shell.toggle_mcp_allowed_host("edge-gateway-01".to_owned(), cx);
            shell.request_save_mcp_settings(cx);
        });
        window.render_frame(app);
        assert!(window.try_find("mcp-save-confirm").is_some());
        assert!(window.try_find("mcp-save-cancel").is_some());
        view.update(app, |shell, cx| {
            shell.confirm_save_mcp_settings(cx);
        });
        window.render_frame(app);
        assert!(
            view.read(app)
                .mcp_settings
                .notice
                .as_deref()
                .is_some_and(|notice| notice.contains("预览模式"))
        );
        view.update(app, |shell, cx| {
            shell.copy_mcp_token(cx);
        });
        assert_eq!(
            app.read_from_clipboard().and_then(|item| item.text()),
            Some(initial_token.clone())
        );
        assert!(!view.read(app).mcp_settings.running);
        assert!(view.read(app).mcp_settings.local_addr.is_none());

        view.update(app, |shell, cx| {
            shell.request_rotate_mcp_token(cx);
        });
        window.render_frame(app);
        assert!(window.try_find("mcp-token-rotate-confirm").is_some());
        view.update(app, |shell, cx| {
            shell.confirm_rotate_mcp_token(cx);
        });
        window.render_frame(app);
        assert_ne!(view.read(app).mcp_settings.config.token, initial_token);
        assert!(view.read(app).mcp_settings.config.enabled);
        assert_eq!(
            view.read(app).mcp_settings.config.allowed_host_ids,
            vec!["edge-gateway-01".to_owned()]
        );
        assert!(!view.read(app).mcp_settings.running);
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
fn node_editor_supports_agent_and_keyboard_interactive_auth(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let runtime_check = runtime.clone();
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("new-node", app);
        window.render_frame(app);
        assert!(window.try_find("auth-agent").is_some());
        assert!(window.try_find("auth-keyboard-interactive").is_some());

        let (name, host) = {
            let shell = view.read(app);
            let editor = shell.node_editor.as_ref().expect("editor");
            (editor.name.clone(), editor.host.clone())
        };
        name.update(app, |state, cx| {
            state.set_value("Agent Gateway", window, cx);
        });
        host.update(app, |state, cx| {
            state.set_value("agent.example.com", window, cx);
        });
        window.click("auth-agent", app);
        window.render_frame(app);
        assert!(window.try_find("node-form-agent-hint").is_some());
        assert!(window.try_find("node-form-password").is_none());
        window.click("node-form-identities-only", app);
        window.render_frame(app);
        window.click("node-form-submit", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            assert!(shell.node_editor.is_none());
            let node = &shell.model.nodes[0];
            assert_eq!(node.auth_method, AuthMethod::Agent);
            assert!(!node.has_credential);
            assert!(node.identities_only);
        }

        window.click("edit-node", app);
        window.render_frame(app);
        window.click("auth-keyboard-interactive", app);
        window.render_frame(app);
        assert!(window.try_find("node-form-password").is_some());
        assert!(window.try_find("node-form-totp-secret").is_some());
        assert!(
            window
                .try_find("node-form-keyboard-interactive-hint")
                .is_some()
        );
        window.click("node-form-submit", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            assert!(shell.node_editor.is_none());
            let node = &shell.model.nodes[0];
            assert_eq!(node.auth_method, AuthMethod::KeyboardInteractive);
            assert!(!node.has_credential);
        }

        window.click("edit-node", app);
        window.render_frame(app);
        window.click("auth-keyboard-interactive", app);
        window.render_frame(app);
        let (password, totp_secret) = {
            let shell = view.read(app);
            let editor = shell.node_editor.as_ref().expect("editor");
            assert_eq!(editor.auth_method, AuthMethodChoice::KeyboardInteractive);
            (editor.password.clone(), editor.totp_secret.clone())
        };
        password.update(app, |state, cx| {
            state.set_value("fallback-password", window, cx);
        });
        totp_secret.update(app, |state, cx| {
            state.set_value("jbsw y3dp ehpk 3pxp", window, cx);
        });
        window.click("node-form-submit", app);
        window.render_frame(app);
        let node_id = {
            let shell = view.read(app);
            let node = &shell.model.nodes[0];
            assert_eq!(node.auth_method, AuthMethod::KeyboardInteractive);
            assert!(node.has_credential);
            assert!(node.has_totp_secret);
            node.id.clone()
        };

        window.click("edit-node", app);
        window.render_frame(app);
        let (name, password, totp_secret) = {
            let shell = view.read(app);
            let editor = shell.node_editor.as_ref().expect("editor");
            assert_eq!(editor.auth_method, AuthMethodChoice::KeyboardInteractive);
            assert!(editor.password.read(app).value().is_empty());
            assert!(editor.totp_secret.read(app).value().is_empty());
            (
                editor.name.clone(),
                editor.password.clone(),
                editor.totp_secret.clone(),
            )
        };
        assert!(window.try_find("node-form-clear-totp").is_some());
        assert!(password.read(app).value().is_empty());
        assert!(totp_secret.read(app).value().is_empty());
        name.update(app, |state, cx| {
            state.set_value("MFA Gateway", window, cx);
        });
        window.click("node-form-submit", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            assert!(shell.node_editor.is_none());
            let node = &shell.model.nodes[0];
            assert_eq!(node.name, "MFA Gateway");
            assert_eq!(node.auth_method, AuthMethod::KeyboardInteractive);
            assert!(node.has_credential);
            assert!(node.has_totp_secret);
        }
        let stored = runtime_check
            .get_node_blocking(&node_id)
            .expect("stored node");
        assert!(stored.has_credential);
        assert!(stored.has_totp_secret);

        window.click("edit-node", app);
        window.render_frame(app);
        window.click("node-form-clear-totp", app);
        window.render_frame(app);
        window.click("node-form-submit", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            let node = &shell.model.nodes[0];
            assert!(node.has_credential);
            assert!(!node.has_totp_secret);
        }
        assert!(
            !runtime_check
                .get_node_blocking(&node_id)
                .expect("stored node")
                .has_totp_secret
        );
    });
}

#[gpui_kit::test]
fn node_editor_saves_outbound_proxy_identity_agent_and_forwarding(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("new-node", app);
        window.render_frame(app);
        let (
            name,
            host,
            user,
            password,
            proxy_host,
            proxy_port,
            proxy_user,
            proxy_password,
            identity_agent,
        ) = view.update(app, |shell, _| {
            let editor = shell.node_editor.as_mut().expect("node editor");
            editor.outbound_proxy_mode = orbit_domain::SshOutboundProxyMode::Socks5;
            editor.forward_agent = true;
            (
                editor.name.clone(),
                editor.host.clone(),
                editor.user.clone(),
                editor.password.clone(),
                editor.outbound_proxy_host.clone(),
                editor.outbound_proxy_port.clone(),
                editor.outbound_proxy_username.clone(),
                editor.outbound_proxy_password.clone(),
                editor.identity_agent.clone(),
            )
        });
        name.update(app, |state, cx| state.set_value("Proxied Host", window, cx));
        host.update(app, |state, cx| state.set_value("10.90.0.8", window, cx));
        user.update(app, |state, cx| state.set_value("ops", window, cx));
        password.update(app, |state, cx| state.set_value("login-secret", window, cx));
        proxy_host.update(app, |state, cx| state.set_value("127.0.0.1", window, cx));
        proxy_port.update(app, |state, cx| state.set_value("11080", window, cx));
        proxy_user.update(app, |state, cx| state.set_value("proxy-user", window, cx));
        proxy_password.update(app, |state, cx| state.set_value("proxy-secret", window, cx));
        identity_agent.update(app, |state, cx| {
            state.set_value("~/.ssh/custom-agent.sock", window, cx)
        });
        window.render_frame(app);
        assert!(window.try_find("node-form-outbound-proxy-host").is_some());
        assert!(window.try_find("node-form-identity-agent").is_some());
        window.click("node-form-submit", app);
        window.render_frame(app);
        let shell = view.read(app);
        assert!(shell.node_editor.is_none());
        let node = &shell.model.nodes[0];
        assert_eq!(
            node.outbound_proxy_mode,
            orbit_domain::SshOutboundProxyMode::Socks5
        );
        assert_eq!(node.outbound_proxy_host, "127.0.0.1");
        assert_eq!(node.outbound_proxy_port, 11080);
        assert_eq!(node.outbound_proxy_username, "proxy-user");
        assert!(node.has_proxy_password);
        assert_eq!(node.identity_agent, "~/.ssh/custom-agent.sock");
        assert!(node.forward_agent);
    });

    cx.update(|window, app| {
        let node = view.read(app).model.nodes[0].clone();
        view.update(app, |shell, cx| {
            shell.open_edit_node(&node, window, cx);
        });
        window.render_frame(app);
        let (proxy_port, proxy_password) = {
            let shell = view.read(app);
            let editor = shell.node_editor.as_ref().expect("edit node");
            assert_eq!(
                editor.outbound_proxy_mode,
                orbit_domain::SshOutboundProxyMode::Socks5
            );
            (
                editor.outbound_proxy_port.clone(),
                editor.outbound_proxy_password.clone(),
            )
        };
        proxy_port.update(app, |state, cx| state.set_value("11081", window, cx));
        proxy_password.update(app, |state, cx| state.set_value("", window, cx));
        window.render_frame(app);
        window.click("node-form-submit", app);
        window.render_frame(app);
        let node = &view.read(app).model.nodes[0];
        assert_eq!(node.outbound_proxy_port, 11081);
        assert!(node.has_proxy_password);
        assert_eq!(node.outbound_proxy_username, "proxy-user");
    });
}

#[gpui_kit::test]
fn node_editor_protocol_switches_defaults_ports_and_limits_auth(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let runtime_check = runtime.clone();
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("new-node", app);
        window.render_frame(app);
        assert!(window.try_find("node-protocol-ssh").is_some());
        assert!(window.try_find("node-protocol-ftp").is_some());
        assert!(window.try_find("node-protocol-ftps").is_some());
        assert!(window.try_find("node-protocol-telnet").is_some());
        assert!(window.try_find("auth-key").is_some());

        window.click("node-protocol-ftp", app);
        window.render_frame(app);
        let (port, password, name, host, user) = {
            let shell = view.read(app);
            let editor = shell.node_editor.as_ref().expect("editor");
            assert_eq!(editor.protocol, MachineProtocol::Ftp);
            assert_eq!(editor.auth_method, AuthMethodChoice::Password);
            assert_eq!(editor.port.read(app).value().as_ref(), "21");
            assert!(window.try_find("auth-key").is_none());
            assert!(window.try_find("node-form-proxy").is_none());
            (
                editor.port.clone(),
                editor.password.clone(),
                editor.name.clone(),
                editor.host.clone(),
                editor.user.clone(),
            )
        };
        name.update(app, |state, cx| state.set_value("FTP Drop", window, cx));
        host.update(app, |state, cx| {
            state.set_value("ftp.example.com", window, cx)
        });
        user.update(app, |state, cx| state.set_value("alice", window, cx));
        password.update(app, |state, cx| state.set_value("ftp-secret", window, cx));

        window.click("node-protocol-ftps", app);
        window.render_frame(app);
        assert_eq!(port.read(app).value().as_ref(), "21");
        window.click("node-protocol-telnet", app);
        window.render_frame(app);
        assert_eq!(port.read(app).value().as_ref(), "23");
        assert!(window.try_find("auth-key").is_none());
        assert!(window.try_find("node-form-proxy").is_none());
        port.update(app, |state, cx| state.set_value("2323", window, cx));
        window.click("node-protocol-ftp", app);
        window.render_frame(app);
        assert_eq!(port.read(app).value().as_ref(), "2323");
        port.update(app, |state, cx| state.set_value("21", window, cx));
        window.render_frame(app);
        window.click("node-form-submit", app);
        window.render_frame(app);
        let ftp_id = {
            let shell = view.read(app);
            assert!(shell.node_editor.is_none());
            let node = &shell.model.nodes[0];
            assert_eq!(node.protocol, MachineProtocol::Ftp);
            assert_eq!(node.port, 21);
            assert_eq!(node.auth_method, AuthMethod::Password);
            assert!(node.has_credential);
            node.id.clone()
        };
        assert!(
            runtime_check
                .list_nodes_blocking()
                .expect("list nodes")
                .iter()
                .any(|node| node.id.to_string() == ftp_id && node.protocol == MachineProtocol::Ftp)
        );
        window.click("edit-node", app);
        window.render_frame(app);
        assert!(
            window
                .try_find(format!("node-protocol-badge-{ftp_id}"))
                .is_some()
        );
        assert!(window.try_find("node-reset-host-key").is_none());
        window.click("node-modal-cancel", app);
        window.render_frame(app);

        window.click("new-node", app);
        window.render_frame(app);
        window.click("node-protocol-telnet", app);
        window.render_frame(app);
        let (name, host, user, port) = {
            let shell = view.read(app);
            let editor = shell.node_editor.as_ref().expect("telnet editor");
            (
                editor.name.clone(),
                editor.host.clone(),
                editor.user.clone(),
                editor.port.clone(),
            )
        };
        name.update(app, |state, cx| {
            state.set_value("Legacy Console", window, cx)
        });
        host.update(app, |state, cx| {
            state.set_value("legacy.example.com", window, cx)
        });
        user.update(app, |state, cx| state.set_value("operator", window, cx));
        assert_eq!(port.read(app).value().as_ref(), "23");
        window.click("node-form-submit", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            assert!(shell.node_editor.is_none());
            let node = shell
                .model
                .nodes
                .iter()
                .find(|node| node.name == "Legacy Console")
                .expect("telnet node");
            assert_eq!(node.protocol, MachineProtocol::Telnet);
            assert_eq!(node.port, 23);
            assert_eq!(node.auth_method, AuthMethod::Password);
            assert!(!node.has_credential);
            assert!(
                window
                    .try_find(format!("node-protocol-badge-{ftp_id}"))
                    .is_some()
            );
        }
        assert!(
            runtime_check
                .get_node_blocking(&ftp_id)
                .expect("stored ftp node")
                .has_credential
        );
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
fn proxy_dialog_validates_local_and_remote_modes_and_persists_saved_rules(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = RuntimePaths::for_data_dir(temp.path());
    let runtime = NativeRuntime::open(paths.clone()).expect("runtime");
    let node = runtime
        .create_node_blocking(MachineInput {
            name: Some("Proxy Node".to_owned()),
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
        window.render_frame(app);
        window.click("sidebar-proxies", app);
        window.render_frame(app);
        assert!(window.try_find("proxy-dialog").is_some());
        assert!(window.try_find("proxy-empty").is_some());
        assert!(window.try_find("proxy-bind-host").is_none());

        window.click("proxy-mode-remote", app);
        window.render_frame(app);
        assert!(window.try_find("proxy-bind-host").is_some());
        let (port, bind_host) = {
            let dialog = view.read(app).proxy_dialog.as_ref().expect("proxy dialog");
            (dialog.port.clone(), dialog.bind_host.clone())
        };
        bind_host.update(app, |state, cx| state.set_value("0.0.0.0", window, cx));
        window.click("proxy-submit", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .proxy_dialog
                .as_ref()
                .and_then(|dialog| dialog.error.as_deref())
                .unwrap_or_default()
                .contains("回环")
        );

        port.update(app, |state, cx| state.set_value("0", window, cx));
        bind_host.update(app, |state, cx| state.set_value("127.0.0.1", window, cx));
        window.render_frame(app);
        window.click("proxy-submit", app);
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            view.read(app).proxy_dialog.as_ref().is_some_and(|dialog| {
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
            "proxy start error timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("proxy-error").is_some());
        assert_eq!(
            view.read(app)
                .proxy_dialog
                .as_ref()
                .expect("proxy dialog")
                .saved
                .len(),
            1
        );
        window.click("proxy-close", app);
        window.render_frame(app);
        assert!(view.read(app).proxy_dialog.is_none());
    });
    let settings = NativeRuntime::open(paths)
        .expect("reopen")
        .settings_blocking()
        .expect("settings");
    let saved = settings
        .extra
        .get("ui.managedProxies")
        .and_then(serde_json::Value::as_array)
        .expect("saved proxies");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["mode"], "remote-socks");
    assert_eq!(saved[0]["port"], 0);
    assert_eq!(saved[0]["bindHost"], "127.0.0.1");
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

        window.click("auth-agent", app);
        window.render_frame(app);
        assert!(window.try_find("node-form-agent-hint").is_some());
        window.click("node-form-submit", app);
        window.render_frame(app);

        window.click("auth-keyboard-interactive", app);
        window.render_frame(app);
        assert!(window.try_find("node-form-password").is_some());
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
        cx.executor().advance_clock(Duration::from_millis(30));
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
fn telnet_preview_and_offline_gate_are_explicit(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    cx.update(|window, app| {
        window.render_frame(app);
        view.update(app, |shell, cx| {
            let node = shell.model.nodes.get_mut(0).expect("demo node");
            node.protocol = MachineProtocol::Telnet;
            node.port = 23;
            node.os = "Telnet 明文会话".to_owned();
            cx.notify();
        });
        window.click("nav-terminal", app);
        window.render_frame(app);
        assert!(window.try_find("telnet-preview-notice").is_some());
        assert!(window.try_find("new-terminal-tab").is_some());
        let shell = view.read(app);
        assert_eq!(shell.terminal_tabs.len(), 1);
        assert_eq!(shell.terminal_tabs[0].kind, TerminalKind::Telnet);
        assert!(matches!(
            shell.terminal_tabs[0].status,
            TerminalStatus::Connected
        ));
        assert!(
            shell.terminal_tabs[0]
                .output_log
                .contains("Telnet 演示会话")
        );
        assert!(window.try_find("telnet-preview-notice").is_some());

        window.click("close-terminal-session", app);
        window.render_frame(app);
        window.click("back-to-fleet", app);
        window.render_frame(app);
        window.click("node-gpu-lab-03", app);
        window.render_frame(app);
        window.click("nav-terminal", app);
        window.render_frame(app);
        assert!(window.try_find("terminal-offline-gate").is_some());
    });
}

#[gpui_kit::test]
fn telnet_terminal_streams_input_reconnects_and_cleans_up_sessions(cx: &mut TestAppContext) {
    use std::io::{Read as _, Write as _};

    cx.update(gpui_kit::init);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("telnet listener");
    listener
        .set_nonblocking(true)
        .expect("nonblocking listener");
    let port = listener.local_addr().expect("telnet addr").port();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let connection_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let received = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
    let server_stop = Arc::clone(&stop);
    let server_count = Arc::clone(&connection_count);
    let server_received = Arc::clone(&received);
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        let mut connections = 0usize;
        while connections < 2
            && !server_stop.load(std::sync::atomic::Ordering::SeqCst)
            && std::time::Instant::now() < deadline
        {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    connections += 1;
                    server_count.store(connections, std::sync::atomic::Ordering::SeqCst);
                    let _ = stream.write_all(format!("login-{connections}: ").as_bytes());
                    let _ = stream.flush();
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
                    let mut connection_input = Vec::new();
                    let mut buffer = [0_u8; 512];
                    loop {
                        if server_stop.load(std::sync::atomic::Ordering::SeqCst) {
                            break;
                        }
                        match stream.read(&mut buffer) {
                            Ok(0) => break,
                            Ok(read) => {
                                connection_input.extend_from_slice(&buffer[..read]);
                                if connection_input.contains(&b'\r')
                                    || connection_input.contains(&b'\n')
                                {
                                    let _ = stream.write_all(b"accepted\r\n");
                                    let _ = stream.flush();
                                    break;
                                }
                            }
                            Err(error)
                                if matches!(
                                    error.kind(),
                                    std::io::ErrorKind::WouldBlock
                                        | std::io::ErrorKind::TimedOut
                                        | std::io::ErrorKind::Interrupted
                                ) => {}
                            Err(_) => break,
                        }
                    }
                    server_received
                        .lock()
                        .expect("received input")
                        .push(connection_input);
                    drop(stream);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let node = runtime
        .create_node_blocking(MachineInput {
            name: Some("Telnet UI".to_owned()),
            protocol: Some("telnet".to_owned()),
            host: Some("127.0.0.1".to_owned()),
            port: Some(u32::from(port)),
            user: Some("demo".to_owned()),
            ..MachineInput::default()
        })
        .expect("telnet node");
    let node_id = node.id.to_string();
    runtime
        .record_status_blocking(
            &node_id,
            MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(1),
                latency_ms: Some(5),
                refresh_error: None,
            },
        )
        .expect("record online");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-terminal", app);
        window.render_frame(app);
        let shell = view.read(app);
        assert_eq!(shell.terminal_tabs.len(), 1);
        assert_eq!(shell.terminal_tabs[0].kind, TerminalKind::Telnet);
        assert!(shell.terminal_tabs[0].dom_key().starts_with("telnet-"));
        assert!(window.try_find("telnet-security-notice").is_some());
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.executor().advance_clock(Duration::from_millis(30));
        cx.run_until_parked();
        let ready = cx.update(|_, app| {
            view.read(app).terminal_tabs.first().is_some_and(|tab| {
                tab.kind == TerminalKind::Telnet
                    && matches!(tab.status, TerminalStatus::Connected)
                    && tab.output_log.contains("login-1:")
            })
        });
        if ready {
            break;
        }
        if std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        let (status, output, connections) = cx.update(|_, app| {
            let tab = view.read(app).terminal_tabs.first();
            (
                tab.map(|tab| format!("{:?}", tab.status)),
                tab.map(|tab| tab.output_log.clone()).unwrap_or_default(),
                connection_count.load(std::sync::atomic::Ordering::SeqCst),
            )
        });
        let pending = cx.update(|_, app| {
            view.read(app)
                .terminal_tabs
                .first()
                .and_then(|tab| tab.telnet_session.as_ref())
                .map(|session| format!("{:?}", session.drain()))
        });
        panic!(
            "telnet connected banner timed out: status={status:?}, connections={connections}, pending={pending:?}, output={output:?}"
        );
    }

    cx.update(|window, app| {
        app.write_to_clipboard(ClipboardItem::new_string("bye".to_owned()));
        view.update(app, |shell, cx| {
            let plain = Modifiers::default();
            let typed = KeyDownEvent {
                keystroke: stroke("d", Some("d"), plain),
                is_held: false,
                prefer_character_input: false,
            };
            shell.handle_terminal_key(&typed, cx);
            let pasted = KeyDownEvent {
                keystroke: stroke(
                    "v",
                    Some("v"),
                    Modifiers {
                        platform: true,
                        ..Default::default()
                    },
                ),
                is_held: false,
                prefer_character_input: false,
            };
            shell.handle_terminal_key(&pasted, cx);
            let enter = KeyDownEvent {
                keystroke: stroke("enter", None, plain),
                is_held: false,
                prefer_character_input: false,
            };
            shell.handle_terminal_key(&enter, cx);
        });
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.executor().advance_clock(Duration::from_millis(30));
        cx.run_until_parked();
        let closed = cx.update(|_, app| {
            view.read(app).terminal_tabs.first().is_some_and(|tab| {
                tab.output_log.contains("accepted") && matches!(tab.status, TerminalStatus::Closed)
            })
        });
        if closed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "telnet remote close timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.update(|window, app| {
        window.render_frame(app);
        let shell = view.read(app);
        let live = &shell.terminal_tabs[0];
        assert!(live.output_log.contains("accepted"));
        assert!(!live.output_log.contains("dbye"));
        assert!(live.snapshot.command_blocks.is_empty());
        assert!(window.try_find("terminal-command-drawer-toggle").is_none());
        assert!(window.try_find("reconnect-terminal").is_some());
        window.click("reconnect-terminal", app);
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.executor().advance_clock(Duration::from_millis(30));
        cx.run_until_parked();
        let reconnected = cx.update(|_, app| {
            view.read(app).terminal_tabs.first().is_some_and(|tab| {
                matches!(tab.status, TerminalStatus::Connected)
                    && tab.output_log.contains("login-2:")
                    && connection_count.load(std::sync::atomic::Ordering::SeqCst) == 2
            })
        });
        if reconnected {
            break;
        }
        if std::time::Instant::now() >= deadline {
            let (status, output, connections) = cx.update(|_, app| {
                let tab = view.read(app).terminal_tabs.first();
                (
                    tab.map(|tab| format!("{:?}", tab.status)),
                    tab.map(|tab| tab.output_log.clone()).unwrap_or_default(),
                    connection_count.load(std::sync::atomic::Ordering::SeqCst),
                )
            });
            panic!(
                "telnet reconnect timed out: status={status:?}, connections={connections}, output={output:?}"
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        received
            .lock()
            .expect("received input")
            .first()
            .is_some_and(|input| input.windows(3).any(|window| window == b"bye")),
        "telnet keyboard/paste input was not delivered"
    );

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("close-terminal-session", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_tabs.is_empty());
        assert!(view.read(app).active_terminal.is_none());
    });
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    server.join().expect("telnet server join");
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
                kind: TerminalKind::Ssh,
                emulator,
                snapshot,
                scroll_remainder: 0.,
                session: None,
                telnet_session: None,
                local_session: None,
                local_spec: None,
                status: TerminalStatus::Connected,
                focus,
                grid_bounds: Default::default(),
                selection: None,
                search: None,
                command_drawer_open: false,
                pending_commands: Vec::new(),
                output_log: String::new(),
                output_log_chars: 0,
                output_log_truncated: false,
                output_tail: String::new(),
                sensitive_prompt_active: false,
                auth_prompt: None,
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
fn protocol_host_cards_gate_features_and_route_ftp_files_without_host_keys(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = RuntimePaths::for_data_dir(temp.path());
    let runtime = NativeRuntime::open(paths.clone()).expect("runtime");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("probe listener");
    let unavailable_port = listener.local_addr().expect("listener addr").port();
    drop(listener);

    let ftp = runtime
        .create_node_blocking(MachineInput {
            name: Some("FTP Drop".to_owned()),
            protocol: Some("ftp".to_owned()),
            host: Some("127.0.0.1".to_owned()),
            port: Some(u32::from(unavailable_port)),
            user: Some("alice".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("secret")),
            ..MachineInput::default()
        })
        .expect("ftp node");
    let telnet = runtime
        .create_node_blocking(MachineInput {
            name: Some("Telnet Console".to_owned()),
            protocol: Some("telnet".to_owned()),
            host: Some("127.0.0.1".to_owned()),
            port: Some(u32::from(unavailable_port)),
            user: Some("operator".to_owned()),
            ..MachineInput::default()
        })
        .expect("telnet node");
    for id in [ftp.id.as_str(), telnet.id.as_str()] {
        runtime
            .record_status_blocking(
                id,
                MachineStatusReport {
                    status: MachineStatus::Online,
                    checked_at: Some(1),
                    latency_ms: Some(8),
                    refresh_error: None,
                },
            )
            .expect("record online");
    }
    let ftp_id = ftp.id.to_string();
    let telnet_id = telnet.id.to_string();
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(
            window
                .try_find(format!("node-protocol-badge-{ftp_id}"))
                .is_some()
        );
        assert!(
            window
                .try_find(format!("node-protocol-badge-{telnet_id}"))
                .is_some()
        );
        let search = view.read(app).search_input.clone().expect("search");
        search.update(app, |state, cx| {
            state.set_value("telnet", window, cx);
        });
        window.render_frame(app);
        assert!(window.try_find(format!("node-{telnet_id}")).is_some());
        assert!(window.try_find(format!("node-{ftp_id}")).is_none());
        search.update(app, |state, cx| {
            state.set_value("ftp", window, cx);
        });
        window.render_frame(app);
        assert!(window.try_find(format!("node-{ftp_id}")).is_some());
        assert!(window.try_find(format!("node-{telnet_id}")).is_none());
        search.update(app, |state, cx| {
            state.set_value("", window, cx);
        });
        window.render_frame(app);

        window.click(format!("node-{ftp_id}"), app);
        window.render_frame(app);
        assert_eq!(view.read(app).model.selected().unwrap().id, ftp_id);
        assert!(window.try_find("protocol-gate-hint").is_some());
        window.click("open-terminal", app);
        window.render_frame(app);
        assert_eq!(view.read(app).model.active_section, AppSection::Fleet);

        window.click("nav-terminal", app);
        window.render_frame(app);
        assert!(window.try_find("terminal-protocol-gate").is_some());
        assert!(window.try_find("terminal-open-files").is_some());
        window.click("terminal-open-files", app);
        window.render_frame(app);
        assert_eq!(view.read(app).model.active_section, AppSection::Files);
        assert!(
            view.read(app)
                .file_browser
                .as_ref()
                .is_some_and(|browser| browser.protocol == MachineProtocol::Ftp)
        );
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
            "FTP browser error state timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !paths.data_dir.join("known-hosts").exists(),
        "FTP browser must not probe SSH host keys"
    );

    cx.update(|window, app| {
        window.render_frame(app);
        let error = view
            .read(app)
            .file_browser
            .as_ref()
            .and_then(|browser| browser.error.as_deref())
            .unwrap_or_default()
            .to_owned();
        assert!(!error.contains("SSH_HOST_KEY_UNKNOWN"), "{error}");
        assert!(error.contains("FTP_"), "{error}");
        assert!(window.try_find("files-retry").is_some());

        view.update(app, |shell, cx| {
            let browser = shell.file_browser.as_mut().expect("ftp browser");
            browser.loading = false;
            browser.error = None;
            browser.status = None;
            browser.entries = vec![
                SftpEntry {
                    name: "logs".to_owned(),
                    path: "/logs".to_owned(),
                    is_dir: true,
                    is_symlink: false,
                    size: 0,
                    modified_ms: Some(1_704_211_445_000),
                    permissions: None,
                },
                SftpEntry {
                    name: "report.pdf".to_owned(),
                    path: "/report.pdf".to_owned(),
                    is_dir: false,
                    is_symlink: false,
                    size: 2048,
                    modified_ms: Some(1_704_211_445_000),
                    permissions: None,
                },
            ];
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("files-protocol-badge").is_some());
        assert!(window.try_find("files-tools").is_some());
        assert!(window.try_find("files-upload-folder").is_some());
        assert!(window.try_find("file-copy-report.pdf").is_none());
        assert!(window.try_find("file-permissions-report.pdf").is_none());
        assert!(window.try_find("file-download-report.pdf").is_some());
        assert!(window.try_find("file-download-dir-logs").is_none());

        window.click("file-delete-logs", app);
        window.render_frame(app);
        assert!(window.try_find("file-delete-recursive-toggle").is_some());
        window.click("file-delete-recursive-toggle", app);
        window.render_frame(app);
        assert!(matches!(
            view.read(app)
                .file_browser
                .as_ref()
                .and_then(|browser| browser.file_action.as_ref()),
            Some(FileAction::Delete {
                recursive: true,
                ..
            })
        ));
        window.click("file-delete-cancel", app);
        window.render_frame(app);

        window.click("files-tools", app);
        window.render_frame(app);
        assert!(view.read(app).file_tools_dialog.is_none());

        window.click("nav-fleet", app);
        window.render_frame(app);
        window.click(format!("node-{telnet_id}"), app);
        window.render_frame(app);
        window.click("nav-files", app);
        window.render_frame(app);
        assert!(window.try_find("files-protocol-gate").is_some());
        window.click("nav-system", app);
        window.render_frame(app);
        assert!(window.try_find("system-protocol-gate").is_some());
        window.click("nav-remote-desktop", app);
        window.render_frame(app);
        assert!(window.try_find("remote-desktop-protocol-gate").is_some());
    });
}

#[gpui_kit::test]
fn file_tools_preview_exposes_all_workflows_without_remote_access(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-files", app);
        window.render_frame(app);
        assert!(window.try_find("files-tools").is_some());

        window.click("files-tools", app);
        window.render_frame(app);
        assert!(window.try_find("file-tools-dialog").is_some());
        assert!(window.try_find("file-tools-search-keyword").is_some());
        assert!(window.try_find("file-tools-search-run").is_some());
        assert!(
            view.read(app)
                .file_tools_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.preview)
        );
        window.click("file-tools-search-run", app);
        window.render_frame(app);
        let dialog = view.read(app).file_tools_dialog.as_ref().expect("dialog");
        assert!(!dialog.busy);
        assert!(dialog.error.is_none());
        assert!(dialog.search_results.is_empty());

        window.click("file-tools-tab-rename", app);
        window.render_frame(app);
        assert!(window.try_find("file-tools-rename-find").is_some());
        assert!(window.try_find("file-tools-rename-preview").is_some());

        window.click("file-tools-tab-download", app);
        window.render_frame(app);
        assert!(window.try_find("file-tools-download-url").is_some());

        window.click("file-tools-tab-archive", app);
        window.render_frame(app);
        assert!(window.try_find("file-tools-archive-path").is_some());
        assert!(window.try_find("file-tools-archive-compress").is_some());
        assert!(window.try_find("file-tools-archive-extract").is_some());

        window.click("file-tools-close", app);
        window.render_frame(app);
        assert!(window.try_find("file-tools-dialog").is_none());
    });
}

#[test]
fn editor_language_mapping_covers_supported_file_types() {
    assert_eq!(super::files::language_for_path("/srv/app/main.rs"), "rust");
    assert_eq!(
        super::files::language_for_path("/srv/app/index.tsx"),
        "typescript"
    );
    assert_eq!(
        super::files::language_for_path("/srv/app/script.sh"),
        "bash"
    );
    assert_eq!(
        super::files::language_for_path("/srv/app/Dockerfile"),
        "dockerfile"
    );
    assert_eq!(
        super::files::language_for_path("/srv/app/compose.yaml"),
        "yaml"
    );
    assert_eq!(
        super::files::language_for_path("/srv/app/README.md"),
        "markdown"
    );
    assert_eq!(
        super::files::language_for_path("/srv/app/.env"),
        "plaintext"
    );
}

#[gpui_kit::test]
fn gpui_init_registers_editor_languages(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let registry = gpui_kit::component::highlighter::LanguageRegistry::singleton();
    for language in [
        "javascript",
        "typescript",
        "json",
        "bash",
        "python",
        "rust",
        "css",
        "html",
        "yaml",
        "markdown",
    ] {
        assert!(
            registry.language(language).is_some(),
            "language {language} was not registered"
        );
    }
    for path in [
        "main.rs",
        "index.tsx",
        "script.sh",
        "compose.yaml",
        "README.md",
    ] {
        let language = super::files::language_for_path(path);
        assert!(
            registry.language(language).is_some(),
            "mapped language {language} for {path} was not registered"
        );
    }
}

#[gpui_kit::test]
fn file_tools_plans_renames_and_surfaces_safe_validation_errors(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let created = runtime
        .create_node_blocking(MachineInput {
            name: Some("File Tools Node".to_owned()),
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
                node_name: "File Tools Node".to_owned(),
                protocol: MachineProtocol::Ssh,
                path: "/srv".to_owned(),
                parent: Some("/".to_owned()),
                entries: vec![
                    SftpEntry {
                        name: "a.txt".to_owned(),
                        path: "/srv/a.txt".to_owned(),
                        is_dir: false,
                        is_symlink: false,
                        size: 1,
                        modified_ms: Some(1),
                        permissions: Some(0o644),
                    },
                    SftpEntry {
                        name: "b.txt".to_owned(),
                        path: "/srv/b.txt".to_owned(),
                        is_dir: false,
                        is_symlink: false,
                        size: 1,
                        modified_ms: Some(1),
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
        window.click("files-tools", app);
        window.render_frame(app);
        window.click("file-tools-tab-rename", app);
        window.render_frame(app);

        let (find, replace) = {
            let dialog = view.read(app).file_tools_dialog.as_ref().expect("dialog");
            (dialog.rename_find.clone(), dialog.rename_replace.clone())
        };
        find.update(app, |state, cx| state.set_value("a.txt", window, cx));
        replace.update(app, |state, cx| state.set_value("b.txt", window, cx));
        window.render_frame(app);
        window.click("file-tools-rename-preview", app);
        window.render_frame(app);
    });
    wait_for_file_tools_idle(cx, &view);
    cx.update(|window, app| {
        window.render_frame(app);
        let dialog = view.read(app).file_tools_dialog.as_ref().expect("dialog");
        assert!(!dialog.busy);
        assert!(
            dialog
                .rename_plan
                .as_ref()
                .is_some_and(|plan| !plan.is_valid())
        );
        assert!(window.try_find("file-tools-rename-conflict-0").is_some());
        assert!(window.try_find("file-tools-rename-execute").is_none());

        let (find, prefix) = {
            let dialog = view.read(app).file_tools_dialog.as_ref().expect("dialog");
            (dialog.rename_find.clone(), dialog.rename_prefix.clone())
        };
        find.update(app, |state, cx| state.set_value("", window, cx));
        prefix.update(app, |state, cx| state.set_value("copy-", window, cx));
        window.render_frame(app);
        window.click("file-tools-rename-preview", app);
        window.render_frame(app);
    });
    wait_for_file_tools_idle(cx, &view);
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("file-tools-rename-preview-0").is_some());
        window.click("file-tools-rename-execute", app);
        window.render_frame(app);
        assert!(
            window
                .try_find("file-tools-rename-execute-confirm")
                .is_some()
        );

        window.click("file-tools-tab-download", app);
        window.render_frame(app);
        let url_input = view
            .read(app)
            .file_tools_dialog
            .as_ref()
            .expect("dialog")
            .download_url
            .clone();
        url_input.update(app, |state, cx| {
            state.set_value("ftp://example.com/a", window, cx)
        });
        window.render_frame(app);
        window.click("file-tools-download-run", app);
        window.render_frame(app);
    });
    wait_for_file_tools_idle(cx, &view);
    cx.update(|window, app| {
        window.render_frame(app);
        let error = view
            .read(app)
            .file_tools_dialog
            .as_ref()
            .and_then(|dialog| dialog.error.as_deref())
            .unwrap_or_default()
            .to_owned();
        assert!(error.contains("HTTP"), "{error}");

        window.click("file-tools-tab-archive", app);
        window.render_frame(app);
        let archive_path = view
            .read(app)
            .file_tools_dialog
            .as_ref()
            .expect("dialog")
            .archive_path
            .clone();
        archive_path.update(app, |state, cx| state.set_value("/srv/a.txt", window, cx));
        window.render_frame(app);
        window.click("file-tools-archive-compress", app);
        window.render_frame(app);
    });
    wait_for_file_tools_idle(cx, &view);
    cx.update(|window, app| {
        window.render_frame(app);
        let error = view
            .read(app)
            .file_tools_dialog
            .as_ref()
            .and_then(|dialog| dialog.error.as_deref())
            .unwrap_or_default();
        assert!(error.contains("正在压缩的目录"), "{error}");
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
                protocol: MachineProtocol::Ssh,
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
                protocol: MachineProtocol::Ssh,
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
                protocol: MachineProtocol::Ssh,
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
                protocol: MachineProtocol::Ssh,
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

struct EditorTestHarness<'a> {
    view: gpui_kit::Entity<OrbitShell>,
    cx: &'a mut gpui_kit::VisualTestContext,
    node_id: String,
    path: String,
    _temp: tempfile::TempDir,
}

fn editor_test_harness<'a>(cx: &'a mut TestAppContext) -> EditorTestHarness<'a> {
    cx.update(gpui_kit::init);
    cx.update(super::bind_command_keys);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let created = runtime
        .create_node_blocking(MachineInput {
            name: Some("Editor Test Node".to_owned()),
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
    let path = "/srv/notes.txt".to_owned();
    let (view, visual_cx) =
        cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));
    visual_cx.update(|window, app| {
        view.update(app, |shell, cx| {
            shell.file_browser = Some(FileBrowser {
                node_id: node_id.clone(),
                node_name: "Editor Test Node".to_owned(),
                protocol: MachineProtocol::Ssh,
                path: "/srv".to_owned(),
                parent: Some("/".to_owned()),
                entries: vec![SftpEntry {
                    name: "notes.txt".to_owned(),
                    path: path.clone(),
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
        visual_cx.run_until_parked();
        let failed = visual_cx.update(|_, app| {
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
    EditorTestHarness {
        view,
        cx: visual_cx,
        node_id,
        path,
        _temp: temp,
    }
}

fn seed_loaded_editor(harness: &mut EditorTestHarness<'_>, content: &str) {
    let view = harness.view.clone();
    let content = content.to_owned();
    harness.cx.update(|window, app| {
        view.update(app, |shell, cx| {
            let editor = shell.file_editor.as_mut().expect("editor");
            editor.loading = false;
            editor.saving = false;
            editor.error = None;
            editor.conflict = false;
            editor.merge = None;
            editor.diff_visible = false;
            editor.diff_cache.replace(None);
            editor.goto_line = None;
            editor.original = content.clone();
            editor.revision = Some(FileRevision {
                size: u64::try_from(content.len()).unwrap_or(u64::MAX),
                modified_ms: Some(1_700_000_000_000),
            });
            editor.encoding = TextEncoding::Utf8;
            editor.line_ending = LineEnding::Lf;
            editor.status = Some("已加载 · test".to_owned());
            let input = editor.input.clone();
            input.update(cx, |state, cx| {
                state.set_readonly(false, cx);
                state.set_value(content.clone(), window, cx);
            });
            cx.notify();
        });
        window.render_frame(app);
    });
}

fn install_remote_conflict(
    harness: &mut EditorTestHarness<'_>,
    local: &str,
    remote: &str,
    revision: FileRevision,
) {
    let view = harness.view.clone();
    let node_id = harness.node_id.clone();
    let path = harness.path.clone();
    let local = local.to_owned();
    let remote = remote.to_owned();
    harness.cx.update(|window, app| {
        let input = view
            .read(app)
            .file_editor
            .as_ref()
            .expect("editor")
            .input
            .clone();
        input.update(app, |state, cx| {
            state.set_value(local.clone(), window, cx);
        });
        window.render_frame(app);
        view.update(app, |shell, cx| {
            assert!(shell.prepare_editor_conflict_merge(cx).is_some());
        });
        window.render_frame(app);
        view.update(app, |shell, cx| {
            shell.finish_editor_conflict_load(
                node_id.clone(),
                path.clone(),
                Ok(TextFile {
                    path: path.clone(),
                    content: remote.clone(),
                    revision: revision.clone(),
                    encoding: TextEncoding::Utf8,
                    line_ending: LineEnding::Lf,
                }),
                window,
                cx,
            );
        });
        window.render_frame(app);
    });
}

#[gpui_kit::test]
fn files_editor_diff_panel_and_goto_line_track_live_content(cx: &mut TestAppContext) {
    let mut harness = editor_test_harness(cx);
    seed_loaded_editor(&mut harness, "one\ntwo\nthree\nfour\nfive\n");
    let view = harness.view.clone();

    harness.cx.update(|window, app| {
        assert!(window.try_find("editor-diff-toggle").is_some());
        window.click("editor-diff-toggle", app);
        window.render_frame(app);
        assert!(window.try_find("editor-diff-panel").is_some());
        assert!(window.try_find("editor-diff-empty").is_some());
        assert!(window.try_find("editor-diff-line-0").is_none());
    });

    let input = harness.cx.update(|_, app| {
        view.read(app)
            .file_editor
            .as_ref()
            .expect("editor")
            .input
            .clone()
    });
    harness.cx.update(|window, app| {
        input.update(app, |state, cx| {
            state.set_value("one\nTWO\nthree\nfour\nfive\nSIX\n", window, cx);
        });
        window.render_frame(app);
        assert!(window.try_find("editor-diff-line-0").is_some());
        assert!(window.try_find("editor-diff-line-1").is_some());
        assert!(window.try_find("editor-diff-line-2").is_none());
        {
            let shell = view.read(app);
            let editor = shell.file_editor.as_ref().expect("editor");
            let cache = editor.diff_cache.borrow();
            let result = &cache.as_ref().expect("diff cache").result;
            assert_eq!(result.additions, 2);
            assert_eq!(result.deletions, 1);
            assert_eq!(result.modifications, 1);
        }

        window.click("editor-diff-toggle", app);
        window.render_frame(app);
        assert!(window.try_find("editor-diff-panel").is_none());
        window.click("editor-go-to-line", app);
        window.render_frame(app);
        assert!(window.try_find("editor-goto-line-input").is_some());
    });

    let goto_input = harness.cx.update(|_, app| {
        view.read(app)
            .file_editor
            .as_ref()
            .and_then(|editor| editor.goto_line.as_ref())
            .expect("goto line state")
            .input
            .clone()
    });
    harness.cx.update(|window, app| {
        goto_input.update(app, |state, cx| {
            state.set_value("99", window, cx);
        });
        window.render_frame(app);
        window.click("editor-goto-line-confirm", app);
        window.render_frame(app);
        assert!(window.try_find("editor-goto-line-error").is_some());
        assert!(window.try_find("editor-goto-line-input").is_some());
    });
    harness.cx.update(|window, app| {
        goto_input.update(app, |state, cx| {
            state.set_value("4", window, cx);
        });
        window.render_frame(app);
        window.click("editor-goto-line-confirm", app);
        window.render_frame(app);
        assert!(window.try_find("editor-goto-line").is_none());
        let shell = view.read(app);
        let editor = shell.file_editor.as_ref().expect("editor");
        assert_eq!(editor.input.read(app).cursor_position().line, 3);
        assert!(
            editor
                .status
                .as_deref()
                .unwrap_or_default()
                .contains("第 4 行")
        );
    });
}

#[gpui_kit::test]
fn files_editor_conflict_merge_applies_three_way_result_and_finishes_save(cx: &mut TestAppContext) {
    let mut harness = editor_test_harness(cx);
    let base = "header\nvalue = 0\nfooter\n";
    let local = "header\nvalue = 1\nfooter\n";
    let remote = "header\nvalue = 0\nfooter = remote\n";
    let merged = "header\nvalue = 1\nfooter = remote\n";
    seed_loaded_editor(&mut harness, base);
    let remote_revision = FileRevision {
        size: u64::try_from(remote.len()).unwrap_or(u64::MAX),
        modified_ms: Some(1_700_000_000_100),
    };
    install_remote_conflict(&mut harness, local, remote, remote_revision.clone());
    let view = harness.view.clone();
    let node_id = harness.node_id.clone();
    let path = harness.path.clone();

    harness.cx.update(|window, app| {
        assert!(window.try_find("editor-merge-panel").is_some());
        assert!(window.try_find("editor-merge-local").is_some());
        assert!(window.try_find("editor-merge-remote").is_some());
        assert!(window.try_find("editor-merge-load").is_some());
        assert!(window.try_find("editor-merge-apply").is_some());
        {
            let shell = view.read(app);
            let editor = shell.file_editor.as_ref().expect("editor");
            let merge = editor.merge.as_ref().expect("merge");
            assert!(editor.conflict);
            assert!(merge.remote.is_some());
            assert_eq!(merge.merged.as_ref().expect("merged").conflicts, 0);
            assert_eq!(merge.merged.as_ref().expect("merged").content, merged);
        }
        window.click("editor-merge-apply", app);
        window.render_frame(app);
        assert!(window.try_find("editor-merge-panel").is_none());
        assert!(window.try_find("editor-dirty").is_some());
        {
            let shell = view.read(app);
            let editor = shell.file_editor.as_ref().expect("editor");
            assert_eq!(editor.input.read(app).value().as_ref(), merged);
            assert_eq!(editor.original, remote);
            assert_eq!(editor.revision.as_ref(), Some(&remote_revision));
            assert!(editor.merge.is_none());
            assert!(!editor.conflict);
            assert!(
                editor
                    .status
                    .as_deref()
                    .unwrap_or_default()
                    .contains("自动合并结果")
            );
        }

        let saved_revision = FileRevision {
            size: u64::try_from(merged.len()).unwrap_or(u64::MAX),
            modified_ms: Some(1_700_000_000_200),
        };
        view.update(app, |shell, cx| {
            shell.finish_editor_save(
                node_id.clone(),
                path.clone(),
                Ok(TextFile {
                    path: path.clone(),
                    content: merged.to_owned(),
                    revision: saved_revision.clone(),
                    encoding: TextEncoding::Utf8,
                    line_ending: LineEnding::Lf,
                }),
                window,
                cx,
            );
        });
        window.render_frame(app);
        assert!(window.try_find("editor-dirty").is_none());
        let shell = view.read(app);
        let editor = shell.file_editor.as_ref().expect("editor");
        assert_eq!(editor.original, merged);
        assert_eq!(editor.revision.as_ref(), Some(&saved_revision));
        assert!(editor.merge.is_none());
        assert!(!editor.conflict);
        assert!(editor.error.is_none());
    });
}

#[gpui_kit::test]
fn files_editor_conflict_error_preserves_local_and_supports_strategy_buttons(
    cx: &mut TestAppContext,
) {
    let mut harness = editor_test_harness(cx);
    seed_loaded_editor(&mut harness, "base\n");
    let view = harness.view.clone();
    let node_id = harness.node_id.clone();
    let path = harness.path.clone();
    let local_after_error = "local after error\n";
    let remote_one = "remote one\n";
    let remote_one_revision = FileRevision {
        size: u64::try_from(remote_one.len()).unwrap_or(u64::MAX),
        modified_ms: Some(1_700_000_000_300),
    };

    harness.cx.update(|window, app| {
        let input = view
            .read(app)
            .file_editor
            .as_ref()
            .expect("editor")
            .input
            .clone();
        input.update(app, |state, cx| {
            state.set_value("local draft\n", window, cx);
        });
        window.render_frame(app);
        view.update(app, |shell, cx| {
            assert!(shell.prepare_editor_conflict_merge(cx).is_some());
        });
        window.render_frame(app);
        assert!(window.try_find("editor-merge-loading").is_some());
        {
            let shell = view.read(app);
            let editor = shell.file_editor.as_ref().expect("editor");
            assert!(
                editor
                    .merge
                    .as_ref()
                    .is_some_and(|merge| merge.loading_remote)
            );
        }
        view.update(app, |shell, cx| {
            shell.finish_editor_conflict_load(
                node_id.clone(),
                path.clone(),
                Err(RuntimeError::InvalidArgument(
                    "No such file or directory".to_owned(),
                )),
                window,
                cx,
            );
        });
        window.render_frame(app);
        assert!(window.try_find("editor-merge-error").is_some());
        assert!(window.try_find("editor-merge-load").is_some());
        {
            let shell = view.read(app);
            let editor = shell.file_editor.as_ref().expect("editor");
            assert_eq!(editor.input.read(app).value().as_ref(), "local draft\n");
            let merge = editor.merge.as_ref().expect("merge");
            assert!(merge.remote.is_none());
            assert!(
                merge
                    .error
                    .as_deref()
                    .unwrap_or_default()
                    .contains("删除或移动")
            );
        }
    });

    harness.cx.update(|window, app| {
        let input = view
            .read(app)
            .file_editor
            .as_ref()
            .expect("editor")
            .input
            .clone();
        input.update(app, |state, cx| {
            state.set_value(local_after_error, window, cx);
        });
        window.render_frame(app);
        view.update(app, |shell, cx| {
            assert!(shell.prepare_editor_conflict_merge(cx).is_some());
            shell.finish_editor_conflict_load(
                node_id.clone(),
                path.clone(),
                Ok(TextFile {
                    path: path.clone(),
                    content: remote_one.to_owned(),
                    revision: remote_one_revision.clone(),
                    encoding: TextEncoding::Utf8,
                    line_ending: LineEnding::Lf,
                }),
                window,
                cx,
            );
        });
        window.render_frame(app);
        window.click("editor-merge-local", app);
        window.render_frame(app);
        assert!(window.try_find("editor-merge-panel").is_none());
        assert!(window.try_find("editor-dirty").is_some());
        {
            let shell = view.read(app);
            let editor = shell.file_editor.as_ref().expect("editor");
            assert_eq!(editor.input.read(app).value().as_ref(), local_after_error);
            assert_eq!(editor.original, remote_one);
            assert_eq!(editor.revision.as_ref(), Some(&remote_one_revision));
            assert!(!editor.conflict);
            assert!(editor.merge.is_none());
            assert!(
                editor
                    .status
                    .as_deref()
                    .unwrap_or_default()
                    .contains("本地覆盖")
            );
        }
    });

    let remote_two = "remote final\n";
    let remote_two_revision = FileRevision {
        size: u64::try_from(remote_two.len()).unwrap_or(u64::MAX),
        modified_ms: Some(1_700_000_000_400),
    };
    install_remote_conflict(
        &mut harness,
        "local again\n",
        remote_two,
        remote_two_revision.clone(),
    );
    harness.cx.update(|window, app| {
        window.click("editor-merge-remote", app);
        window.render_frame(app);
        assert!(window.try_find("editor-merge-panel").is_none());
        assert!(window.try_find("editor-dirty").is_none());
        let shell = view.read(app);
        let editor = shell.file_editor.as_ref().expect("editor");
        assert_eq!(editor.input.read(app).value().as_ref(), remote_two);
        assert_eq!(editor.original, remote_two);
        assert_eq!(editor.revision.as_ref(), Some(&remote_two_revision));
        assert!(!editor.conflict);
        assert!(editor.merge.is_none());
    });
}

#[gpui_kit::test]
fn files_editor_diff_panel_degrades_large_changes_safely(cx: &mut TestAppContext) {
    let mut harness = editor_test_harness(cx);
    let base = (0..=4_000)
        .map(|index| format!("base line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let changed = (0..=4_000)
        .map(|index| format!("changed line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    seed_loaded_editor(&mut harness, &base);
    let view = harness.view.clone();
    let input = harness.cx.update(|_, app| {
        view.read(app)
            .file_editor
            .as_ref()
            .expect("editor")
            .input
            .clone()
    });
    harness.cx.update(|window, app| {
        input.update(app, |state, cx| {
            state.set_value(changed, window, cx);
        });
        window.render_frame(app);
        window.click("editor-diff-toggle", app);
        window.render_frame(app);
        assert!(window.try_find("editor-diff-panel").is_some());
        assert!(window.try_find("editor-diff-notice").is_some());
        assert!(window.try_find("editor-diff-line-0").is_some());
        assert!(window.try_find("editor-diff-line-truncated").is_some());
        let shell = view.read(app);
        let editor = shell.file_editor.as_ref().expect("editor");
        let cache = editor.diff_cache.borrow();
        let result = &cache.as_ref().expect("diff cache").result;
        assert!(result.approximate);
        assert!(matches!(
            result.limited,
            Some(super::diff::DiffLimit::Chunked { .. })
        ));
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
                protocol: MachineProtocol::Ssh,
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

fn wait_for_file_tools_idle(cx: &mut TestAppContext, view: &gpui_kit::Entity<OrbitShell>) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let idle = cx.update(|app| {
            view.read(app)
                .file_tools_dialog
                .as_ref()
                .is_none_or(|dialog| !dialog.busy)
        });
        if idle {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "file tools state timed out"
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
            assert!(window.try_find("system-log-filter").is_some());
            assert!(window.try_find("system-log-copy").is_some());
            assert!(window.try_find("system-log-export").is_some());
            assert!(demo_view.read(app).system_state.is_none());

            let filter = demo_view
                .read(app)
                .system_log_filter_input
                .clone()
                .expect("system log filter");
            filter.update(app, |state, cx| {
                state.set_value("kernel", window, cx);
            });
            window.render_frame(app);
            let inventory = SystemInventory {
                hostname: "edge-gateway-01".to_owned(),
                recent_logs: vec![
                    "2026-12-31T18:56:00Z edge-gateway-01 sshd: accepted key".to_owned(),
                    "2026-12-31T18:57:40Z edge-gateway-01 kernel: [12345.678] eth0: link up"
                        .to_owned(),
                ],
                ..SystemInventory::default()
            };
            demo_view.update(app, |shell, cx| {
                let logs = shell.filtered_system_logs(&inventory, cx);
                shell.copy_system_logs(&logs, cx);
            });
            window.render_frame(app);
            assert_eq!(
                app.read_from_clipboard().and_then(|item| item.text()),
                Some(
                    "2026-12-31T18:57:40Z edge-gateway-01 kernel: [12345.678] eth0: link up"
                        .to_owned()
                )
            );
            assert!(demo_view.read(app).model.activity.contains("1 行系统日志"));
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
                    lvm_logical_volumes: vec![orbit_runtime::LvmLogicalVolume {
                        name: "data".to_owned(),
                        volume_group: "vg-data".to_owned(),
                        size: 1024,
                        attributes: "-wi-------".to_owned(),
                        path: "/dev/vg-data/data".to_owned(),
                    }],
                    luks_volumes: vec![orbit_runtime::LuksVolume {
                        name: "luks-backup".to_owned(),
                        kind: "crypt".to_owned(),
                        filesystem: "ext4".to_owned(),
                        size: 2048,
                        mountpoint: String::new(),
                    }],
                    compose_projects: vec![orbit_runtime::ComposeProject {
                        name: "edge-stack".to_owned(),
                        status: "running(2)".to_owned(),
                        config_files: "/srv/edge/compose.yaml".to_owned(),
                    }],
                    threads: vec![orbit_runtime::ThreadInfo {
                        pid: 1201,
                        parent_pid: 1,
                        tid: 1208,
                        cpu: "1.5".to_owned(),
                        state: "Sl".to_owned(),
                        command: "nginx".to_owned(),
                    }],
                    network_backends: vec!["netplan|/etc/netplan/config.yaml".to_owned()],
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
        assert!(window.try_find("system-lvm-toggle-0").is_some());
        assert!(window.try_find("system-luks-close-0").is_some());
        assert!(window.try_find("system-compose-stop-0").is_some());
        assert!(window.try_find("system-compose-restart-0").is_some());
        assert!(window.try_find("system-thread-list").is_some());
        for _ in 0..8 {
            let target = window
                .try_find("system-restart-nginx.service")
                .expect("restart service anchor");
            if target.visible() {
                break;
            }
            let viewport = window
                .try_find("system-detail")
                .expect("system detail")
                .bounds();
            let delta_y = viewport.center().y - target.bounds().center().y;
            window.scroll(
                "system-detail",
                ScrollDelta::Pixels(point(px(0.), delta_y)),
                app,
            );
            window.render_frame(app);
        }
        assert!(
            window
                .try_find("system-restart-nginx.service")
                .is_some_and(|target| target.visible())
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
fn system_network_editor_validates_and_confirms_disconnect_risk(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);

    {
        let (demo_view, demo_cx) = cx.add_window_view(|_, _| OrbitShell::new());
        demo_cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-system", app);
            window.render_frame(app);
            assert!(window.try_find("system-network-config").is_some());
            assert!(window.try_find("system-network-edit-0").is_none());
            assert!(window.try_find("system-monitor-history").is_some());
            assert!(window.try_find("system-trend-cpu").is_some());
            assert!(window.try_find("system-trend-memory").is_some());
            assert!(window.try_find("system-trend-disk").is_some());
            assert!(window.try_find("system-trend-network").is_some());
            assert!(window.try_find("system-monitor-overview").is_some());
            assert!(window.try_find("system-alert-summary").is_some());
            assert!(window.try_find("system-alert-empty").is_some());
            assert!(demo_view.read(app).network_config_editor.is_none());
        });
    }

    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let created = runtime
        .create_node_blocking(MachineInput {
            name: Some("Network Node".to_owned()),
            host: Some("127.0.0.1".to_owned()),
            port: Some(22),
            user: Some("root".to_owned()),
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
                latency_ms: Some(8),
                refresh_error: None,
            },
        )
        .expect("record online");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            shell.system_state = Some(SystemState {
                node_id: node_id.clone(),
                node_name: "Network Node".to_owned(),
                loading: false,
                error: None,
                inventory: Some(SystemInventory {
                    hostname: "network-node".to_owned(),
                    captured_at_unix: Some(1_798_734_000),
                    cpu_cores: Some(8),
                    load_average: Some((0.6, 0.4, 0.3)),
                    memory_total: Some(16 * 1024 * 1024 * 1024),
                    memory_available: Some(9 * 1024 * 1024 * 1024),
                    disk_total: Some(128 * 1024 * 1024 * 1024),
                    disk_used: Some(64 * 1024 * 1024 * 1024),
                    network_backends: vec![
                        "netplan|/etc/netplan/90-orbitdesk-eth0.yaml".to_owned(),
                    ],
                    network_interfaces: vec![
                        orbit_runtime::NetworkInterfaceConfig {
                            name: "eth0".to_owned(),
                            state: "UP".to_owned(),
                            mac_address: Some("52:54:00:12:34:56".to_owned()),
                            mtu: Some(1500),
                            addresses: vec!["10.0.0.10/24".to_owned()],
                            gateway: Some("10.0.0.1".to_owned()),
                            dns_servers: vec!["1.1.1.1".to_owned()],
                            dhcp: Some(false),
                            backend: Some("netplan".to_owned()),
                            profile: None,
                            config_file: Some("/etc/netplan/90-orbitdesk-eth0.yaml".to_owned()),
                            parent: None,
                            vlan_id: None,
                        },
                        orbit_runtime::NetworkInterfaceConfig {
                            name: "eth1".to_owned(),
                            state: "UP".to_owned(),
                            mac_address: None,
                            mtu: Some(9000),
                            addresses: vec!["172.16.0.20/24".to_owned()],
                            gateway: None,
                            dns_servers: Vec::new(),
                            dhcp: Some(true),
                            backend: Some("NetworkManager".to_owned()),
                            profile: Some("corp-uplink".to_owned()),
                            config_file: None,
                            parent: None,
                            vlan_id: None,
                        },
                    ],
                    ..SystemInventory::default()
                }),
            });
            shell.model.select_section(AppSection::System);
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("system-network-config").is_some());
        assert!(window.try_find("system-network-edit-0").is_some());
        assert!(window.try_find("system-network-edit-1").is_some());
        assert!(window.try_find("system-monitor-history").is_some());
        assert!(window.try_find("system-monitor-clear-history").is_some());

        window.click("system-network-edit-0", app);
        window.render_frame(app);
        assert!(window.try_find("network-config-editor").is_some());
        assert!(window.try_find("network-editor-addresses").is_some());
        assert!(window.try_find("network-editor-gateway").is_some());
        assert!(window.try_find("network-editor-dns").is_some());
        assert!(window.try_find("network-editor-profile").is_none());
        let editor = view
            .read(app)
            .network_config_editor
            .clone()
            .expect("network editor");
        assert_eq!(editor.node_id, node_id);
        assert_eq!(editor.interface, "eth0");
        assert_eq!(editor.backend, orbit_runtime::NetworkConfigBackend::Netplan);

        editor.addresses_input.update(app, |state, cx| {
            state.set_value("127.0.0.1/24", window, cx);
        });
        window.click("network-editor-review", app);
        window.render_frame(app);
        assert!(view.read(app).system_action.is_none());
        assert!(window.try_find("network-editor-error").is_some());
        assert!(
            view.read(app)
                .network_config_editor
                .as_ref()
                .and_then(|editor| editor.error.as_deref())
                .is_some_and(|error| error.contains("回环"))
        );

        editor.addresses_input.update(app, |state, cx| {
            state.set_value("10.20.0.50/24", window, cx);
        });
        editor.gateway_input.update(app, |state, cx| {
            state.set_value("10.20.0.1", window, cx);
        });
        editor.dns_input.update(app, |state, cx| {
            state.set_value("1.1.1.1, 2606:4700:4700::1111", window, cx);
        });
        window.click("network-editor-review", app);
        window.render_frame(app);
        assert!(window.try_find("system-action-dialog").is_some());
        assert!(window.try_find("system-action-network-warning").is_some());
        assert!(window.try_find("system-action-confirm").is_some());
        assert!(view.read(app).network_config_editor.is_some());
        let action = view.read(app).system_action.as_ref().expect("action");
        match &action.operation {
            orbit_runtime::SystemOperation::ApplyNetworkConfig(plan) => {
                assert_eq!(plan.interface, "eth0");
                assert_eq!(plan.backend, orbit_runtime::NetworkConfigBackend::Netplan);
                assert_eq!(
                    plan.address,
                    orbit_runtime::NetworkAddressConfig::Static {
                        addresses: vec!["10.20.0.50/24".to_owned()],
                        gateway: Some("10.20.0.1".to_owned()),
                        dns_servers: vec!["1.1.1.1".to_owned(), "2606:4700:4700::1111".to_owned(),],
                    }
                );
            }
            other => panic!("unexpected operation: {other:?}"),
        }

        window.click("system-action-cancel", app);
        window.render_frame(app);
        assert!(view.read(app).system_action.is_none());
        assert!(window.try_find("network-config-editor").is_some());
        window.click("network-editor-cancel", app);
        window.render_frame(app);
        assert!(view.read(app).network_config_editor.is_none());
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

#[test]
fn ai_context_redacts_credentials_and_private_keys() {
    let raw = concat!(
        "plain diagnostic line\n",
        "password = hunter2-secret\n",
        "Authorization: Bearer bearer-secret-token\n",
        "DATABASE_URL=postgres://alice:url-secret@db.internal:5432/app\n",
        "API_KEY=sk-hidden-key-value\n",
        "-----BEGIN OPENSSH PRIVATE KEY-----\n",
        "private-key-material\n",
        "-----END OPENSSH PRIVATE KEY-----\n",
        "ghp_hiddenGitHubToken\n",
    );
    let redacted = super::ai::redact_ai_context(raw);
    for secret in [
        "hunter2-secret",
        "bearer-secret-token",
        "url-secret",
        "sk-hidden-key-value",
        "private-key-material",
        "ghp_hiddenGitHubToken",
    ] {
        assert!(
            !redacted.contains(secret),
            "secret leaked: {secret}\n{redacted}"
        );
    }
    assert!(redacted.contains("plain diagnostic line"));
    assert!(redacted.contains("[REDACTED PRIVATE KEY]"));
    assert!(redacted.contains("[REDACTED SENSITIVE LINE]"));

    let node = super::OrbitViewModel::demo()
        .selected()
        .cloned()
        .expect("demo node");
    let context =
        super::ai::build_ai_context_text(Some(&node), Some("token=log-secret\nhealthy line"), true);
    assert!(context.contains(&node.name));
    assert!(context.contains("healthy line"));
    assert!(!context.contains("log-secret"));
    let without_context =
        super::ai::build_ai_context_text(Some(&node), Some("token=log-secret"), false);
    assert!(!without_context.contains(&node.name));
    assert!(!without_context.contains("log-secret"));
}

#[gpui_kit::test]
fn ai_workbench_preview_config_streams_stops_and_approves_tools(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-ai", app);
        window.render_frame(app);
        assert_eq!(view.read(app).model.active_section, AppSection::Ai);
        assert!(window.try_find("ai-workbench").is_some());
        assert!(window.try_find("ai-preview-notice").is_some());
        assert!(window.try_find("ai-session-search").is_some());
        assert!(window.try_find("ai-prompt-input").is_some());
        assert!(window.try_find("ai-export-json").is_some());
        assert!(window.try_find("ai-export-markdown").is_some());
        assert!(view.read(app).ai.preview);
        assert_eq!(view.read(app).ai.providers.len(), 1);
        assert_eq!(view.read(app).ai.sessions.len(), 2);

        window.click("ai-configure-providers", app);
        window.render_frame(app);
        assert!(window.try_find("ai-provider-panel").is_some());
        window.click("ai-provider-new", app);
        window.render_frame(app);
        assert!(window.try_find("ai-provider-name").is_some());
        let form = view
            .read(app)
            .ai
            .provider_form
            .as_ref()
            .expect("provider form");
        let name = form.name.clone();
        let base_url = form.base_url.clone();
        let model = form.model.clone();
        let api_key = form.api_key.clone();
        name.update(app, |state, cx| state.set_value("Preview API", window, cx));
        base_url.update(app, |state, cx| {
            state.set_value("https://preview.example/v1", window, cx)
        });
        model.update(app, |state, cx| {
            state.set_value("preview-model", window, cx)
        });
        api_key.update(app, |state, cx| {
            state.set_value("preview-only-key", window, cx)
        });
        window.render_frame(app);
        window.click("ai-provider-test", app);
        assert!(
            view.read(app)
                .ai
                .provider_form
                .as_ref()
                .is_some_and(|form| form.busy),
            "provider test click did not start"
        );
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        let finished = cx.update(|_, app| {
            view.read(app)
                .ai
                .provider_form
                .as_ref()
                .is_some_and(|form| !form.busy)
        });
        if finished {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "provider test timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(
            view.read(app)
                .ai
                .provider_form
                .as_ref()
                .and_then(|form| form.status.as_deref())
                .is_some_and(|status| status.contains("测试通过"))
        );
        window.click("ai-provider-save", app);
        window.render_frame(app);
        assert!(!view.read(app).ai.provider_panel_open);
        assert_eq!(view.read(app).ai.providers.len(), 2);
        assert!(
            view.read(app)
                .ai
                .selected_provider()
                .is_some_and(|provider| provider.model == "preview-model"
                    && provider.has_api_key())
        );

        window.click("ai-new-session", app);
        window.render_frame(app);
        assert_eq!(view.read(app).ai.sessions.len(), 3);
        let prompt = view
            .read(app)
            .ai
            .prompt_input
            .clone()
            .expect("prompt input");
        prompt.update(app, |state, cx| {
            state.set_value("请检查当前节点", window, cx)
        });
        window.render_frame(app);
        window.click("ai-send-message", app);
        window.render_frame(app);
        assert!(view.read(app).ai.streaming);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(6);
    loop {
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        let finished = cx.update(|_, app| {
            let shell = view.read(app);
            !shell.ai.streaming
                && shell
                    .ai
                    .selected_session()
                    .is_some_and(|session| session.messages.len() >= 2)
        });
        if finished {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "preview stream timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(
            view.read(app)
                .ai
                .selected_session()
                .expect("session")
                .messages
                .last()
                .is_some_and(|message| message.content.contains("预览模式的演示回答"))
        );

        let prompt = view
            .read(app)
            .ai
            .prompt_input
            .clone()
            .expect("prompt input");
        prompt.update(app, |state, cx| state.set_value("立即停止", window, cx));
        window.render_frame(app);
        window.click("ai-send-message", app);
        window.render_frame(app);
        assert!(window.try_find("ai-stop-generation").is_some());
        window.click("ai-stop-generation", app);
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        let stopped = cx.update(|_, app| {
            let shell = view.read(app);
            !shell.ai.streaming
                && shell
                    .ai
                    .notice
                    .as_deref()
                    .is_some_and(|notice| notice.contains("停止"))
        });
        if stopped {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "stop generation timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("ai-mode-agent", app);
        window.render_frame(app);
        let prompt = view
            .read(app)
            .ai
            .prompt_input
            .clone()
            .expect("prompt input");
        prompt.update(app, |state, cx| state.set_value("检查当前主机", window, cx));
        window.render_frame(app);
        window.click("ai-send-message", app);
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        let pending = cx.update(|_, app| !view.read(app).ai.pending_tools.is_empty());
        if pending {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "tool approval timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        let shell = view.read(app);
        assert!(!shell.ai.streaming);
        assert_eq!(shell.ai.pending_tools.len(), 1);
        let call_id = shell.ai.pending_tools[0].request.call.id.clone();
        assert_eq!(
            shell.ai.pending_tools[0].request.call.name,
            "get_current_host"
        );
        assert!(
            !shell
                .ai
                .selected_session()
                .expect("session")
                .messages
                .iter()
                .any(|message| message.role == ChatRole::Tool)
        );
        assert!(
            window
                .try_find(format!("ai-tool-approve-{call_id}"))
                .is_some()
        );
        assert!(window.try_find(format!("ai-tool-deny-{call_id}")).is_some());
        window.click(format!("ai-tool-approve-{call_id}"), app);
        window.render_frame(app);
        assert!(
            view.read(app).ai.pending_tools.is_empty(),
            "tool approve click did not clear pending call"
        );
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(6);
    loop {
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        let finished = cx.update(|_, app| {
            let shell = view.read(app);
            !shell.ai.streaming
                && shell.ai.pending_tools.is_empty()
                && shell
                    .ai
                    .selected_session()
                    .and_then(|session| {
                        session
                            .messages
                            .iter()
                            .rev()
                            .find(|message| message.role == ChatRole::Assistant)
                    })
                    .is_some_and(|message| message.content.contains("预览模式的演示回答"))
        });
        if finished {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "post-approval response timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        let shell = view.read(app);
        let session = shell.ai.selected_session().expect("session");
        assert!(
            session
                .messages
                .iter()
                .any(|message| message.role == ChatRole::Tool
                    && message.content.contains("edge-gateway-01"))
        );
        assert_eq!(
            shell
                .ai
                .tool_loop
                .as_ref()
                .map(|tool_loop| tool_loop.rounds_used()),
            Some(1)
        );

        window.click("ai-rename-session", app);
        window.render_frame(app);
        let rename = view
            .read(app)
            .ai
            .rename_input
            .clone()
            .expect("rename input");
        rename.update(app, |state, cx| state.set_value("运维排查会话", window, cx));
        window.render_frame(app);
        window.click("ai-rename-save", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app)
                .ai
                .selected_session()
                .map(|session| session.title.as_str()),
            Some("运维排查会话")
        );
        window.click("ai-delete-session", app);
        window.render_frame(app);
        assert_eq!(view.read(app).ai.sessions.len(), 2);
    });
}

#[gpui_kit::test]
fn notes_preview_search_folders_markdown_save_favorite_and_trash_restore(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    cx.update(|window, app| {
        window.render_frame(app);
        view.update(app, |shell, cx| {
            shell.model.select_section(AppSection::Notes);
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("notes-view").is_some());
        assert!(window.try_find("note-search").is_some());
        assert!(window.try_find("note-title-input").is_some());
        assert!(window.try_find("note-body-input").is_some());
        assert!(window.try_find("note-row-preview-note-database").is_some());
        assert!(
            window
                .try_find("note-folder-preview-folder-linux")
                .is_some()
        );

        window.click("note-folder-preview-folder-linux", app);
        window.render_frame(app);
        assert!(window.try_find("note-row-preview-note-database").is_some());
        assert!(window.try_find("note-row-preview-note-network").is_none());
        window.click("note-folder-all", app);
        window.render_frame(app);

        let search = view
            .read(app)
            .notes
            .search_input
            .clone()
            .expect("note search");
        search.update(app, |state, cx| {
            state.set_value("不存在的关键词", window, cx);
        });
        window.render_frame(app);
        assert!(window.try_find("note-row-preview-note-database").is_none());
        search.update(app, |state, cx| state.set_value("", window, cx));
        window.render_frame(app);

        window.click("note-new", app);
        window.render_frame(app);
        let title = view.read(app).notes.title_input.clone().expect("title");
        let body = view.read(app).notes.body_input.clone().expect("body");
        let tags = view.read(app).notes.tags_input.clone().expect("tags");
        let host = view.read(app).notes.host_input.clone().expect("host");
        let path = view.read(app).notes.path_input.clone().expect("path");
        title.update(app, |state, cx| state.set_value("预览新建笔记", window, cx));
        body.update(app, |state, cx| {
            state.set_value("# 预览新建\n\n- 检查指标\n- 记录结论", window, cx)
        });
        tags.update(app, |state, cx| state.set_value("ops, preview", window, cx));
        host.update(app, |state, cx| {
            state.set_value("edge-gateway-01", window, cx)
        });
        path.update(app, |state, cx| {
            state.set_value("~/notes/preview.md", window, cx)
        });
        window.render_frame(app);
        window.click("note-save", app);
        window.render_frame(app);
        let created = view
            .read(app)
            .notes
            .notes
            .iter()
            .find(|note| note.title == "预览新建笔记")
            .cloned()
            .expect("created note");
        assert_eq!(created.tags, vec!["ops", "preview"]);
        assert_eq!(created.host_id, "edge-gateway-01");

        let favorite_id = created.id.clone();
        window.click(format!("note-favorite-{}", favorite_id.as_str()), app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .notes
                .notes
                .iter()
                .find(|note| note.id == favorite_id)
                .expect("note")
                .is_favorite
        );

        window.click("note-preview-toggle", app);
        window.render_frame(app);
        assert!(window.try_find("note-md-preview").is_some());
        window.click("note-preview-toggle", app);
        window.render_frame(app);

        window.click("note-delete", app);
        window.render_frame(app);
        assert!(
            !view
                .read(app)
                .notes
                .notes
                .iter()
                .any(|note| note.title == "预览新建笔记")
        );
        let trash_id = view
            .read(app)
            .trash
            .entries
            .iter()
            .find(|entry| {
                entry.kind == orbit_domain::TrashKind::Note && entry.remark == "预览新建笔记"
            })
            .map(|entry| entry.id.clone())
            .expect("preview note trash entry");

        window.click("nav-trash", app);
        window.render_frame(app);
        assert!(window.try_find("trash-view").is_some());
        assert!(
            window
                .try_find(format!("trash-entry-{}", trash_id.as_str()))
                .is_some()
        );
        window.click(format!("trash-entry-{}", trash_id.as_str()), app);
        window.render_frame(app);
        window.click("trash-restore", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .notes
                .notes
                .iter()
                .any(|note| note.title == "预览新建笔记")
        );
        assert!(
            !view
                .read(app)
                .trash
                .entries
                .iter()
                .any(|entry| entry.id == trash_id)
        );
    });
}

#[gpui_kit::test]
fn trash_preview_filters_policy_restore_and_confirmed_permanent_delete(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    cx.update(|window, app| {
        window.render_frame(app);
        view.update(app, |shell, cx| {
            shell.model.select_section(AppSection::Trash);
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("trash-view").is_some());
        assert!(
            window
                .try_find("trash-entry-trash-preview-config")
                .is_some()
        );
        assert!(
            window
                .try_find("trash-entry-trash-preview-remote")
                .is_some()
        );
        assert!(window.try_find("trash-entry-trash-preview-note").is_some());
        assert!(window.try_find("trash-local-path").is_some());
        let initial_count = view.read(app).trash.entries.len();
        let local_path = view
            .read(app)
            .trash
            .local_path_input
            .clone()
            .expect("local path input");
        local_path.update(app, |state, cx| {
            state.set_value("/tmp/preview-local.txt", window, cx)
        });
        window.render_frame(app);
        window.click("trash-local-add", app);
        window.render_frame(app);
        assert_eq!(view.read(app).trash.entries.len(), initial_count + 1);
        let local_id = view
            .read(app)
            .trash
            .entries
            .last()
            .expect("local preview entry")
            .id
            .clone();
        window.click(format!("trash-entry-{}", local_id.as_str()), app);
        window.render_frame(app);
        window.click("trash-restore", app);
        window.render_frame(app);
        assert_eq!(view.read(app).trash.entries.len(), initial_count);

        window.click("trash-kind-note", app);
        window.render_frame(app);
        assert!(window.try_find("trash-entry-trash-preview-note").is_some());
        assert!(
            window
                .try_find("trash-entry-trash-preview-config")
                .is_none()
        );
        window.click("trash-kind-all", app);
        window.click("trash-source-remote", app);
        window.render_frame(app);
        assert!(
            window
                .try_find("trash-entry-trash-preview-remote")
                .is_some()
        );
        assert!(
            window
                .try_find("trash-entry-trash-preview-config")
                .is_none()
        );
        window.click("trash-source-all", app);
        window.click("trash-date-24h", app);
        window.render_frame(app);
        assert!(
            window
                .try_find("trash-entry-trash-preview-config")
                .is_some()
        );
        window.click("trash-date-all", app);
        window.render_frame(app);

        let retention = view
            .read(app)
            .trash
            .retention_input
            .clone()
            .expect("retention");
        let max_gb = view.read(app).trash.max_gb_input.clone().expect("max gb");
        let max_entries = view
            .read(app)
            .trash
            .max_entries_input
            .clone()
            .expect("max entries");
        retention.update(app, |state, cx| state.set_value("9", window, cx));
        max_gb.update(app, |state, cx| state.set_value("2", window, cx));
        max_entries.update(app, |state, cx| state.set_value("50", window, cx));
        window.click("trash-auto-toggle", app);
        window.render_frame(app);
        window.click("trash-policy-save", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            assert_eq!(shell.trash.policy.retention_days, 9);
            assert_eq!(shell.trash.policy.max_entries, Some(50));
            assert!(!shell.trash.policy.auto_purge_expired);
        }

        window.click("trash-entry-trash-preview-note", app);
        window.render_frame(app);
        window.click("trash-restore", app);
        window.render_frame(app);
        assert!(window.try_find("trash-entry-trash-preview-note").is_none());
        assert!(
            view.read(app)
                .notes
                .notes
                .iter()
                .any(|note| note.title == "旧的应急手册")
        );

        view.update(app, |shell, cx| {
            if let Some(entry) = shell
                .trash
                .entries
                .iter_mut()
                .find(|entry| entry.id.as_str() == "trash-preview-remote")
            {
                entry.expires_at = Some(1);
            }
            cx.notify();
        });
        window.render_frame(app);
        window.click("trash-cleanup", app);
        window.render_frame(app);
        assert!(
            window
                .try_find("trash-entry-trash-preview-remote")
                .is_none()
        );

        window.click("trash-select-all", app);
        window.render_frame(app);
        window.click("trash-delete", app);
        window.render_frame(app);
        assert!(window.try_find("trash-delete-confirm").is_some());
        window.click("trash-delete-cancel", app);
        window.render_frame(app);
        assert!(!view.read(app).trash.entries.is_empty());
        window.click("trash-delete", app);
        window.render_frame(app);
        window.click("trash-delete-confirm", app);
        window.render_frame(app);
        assert!(view.read(app).trash.entries.is_empty());
        assert_eq!(view.read(app).trash.usage.entry_count, 0);
    });
}

#[cfg(unix)]
#[gpui_kit::test]
fn local_terminal_preview_opens_multiple_shells_outputs_and_closes(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    view.update(cx, |shell, _| {
        shell.local_terminal_profile = LocalTerminalProfile {
            shell: "/bin/sh".to_owned(),
            ..LocalTerminalProfile::default()
        };
    });
    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-terminal", app);
        window.render_frame(app);
        assert!(window.try_find("new-local-terminal").is_some());
        window.click("new-local-terminal", app);
        window.render_frame(app);
        let shell = view.read(app);
        assert_eq!(shell.terminal_tabs.len(), 1);
        assert_eq!(shell.terminal_tabs[0].kind, TerminalKind::Local);
        assert_eq!(shell.active_terminal, Some(shell.terminal_tabs[0].id));
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        cx.executor().advance_clock(Duration::from_millis(40));
        cx.run_until_parked();
        let connected = cx.update(|window, app| {
            window.render_frame(app);
            view.read(app).terminal_tabs.first().is_some_and(|tab| {
                tab.kind == TerminalKind::Local && matches!(tab.status, TerminalStatus::Connected)
            })
        });
        if connected {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "local terminal did not connect"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    cx.update(|_, app| {
        view.update(app, |shell, cx| {
            let live = shell.terminal_tabs.first_mut().expect("local terminal");
            assert!(live.send_input(b"printf 'local-ui-ok\\n'\r".to_vec()));
            cx.notify();
        });
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        cx.executor().advance_clock(Duration::from_millis(40));
        cx.run_until_parked();
        let saw_output = cx.update(|window, app| {
            window.render_frame(app);
            view.read(app)
                .terminal_tabs
                .first()
                .is_some_and(|tab| tab.output_log.contains("local-ui-ok"))
        });
        if saw_output {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "local terminal never produced output"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    cx.update(|window, app| {
        window.render_frame(app);
        let first_id = view.read(app).terminal_tabs[0].id;
        assert!(
            window
                .try_find(format!("terminal-tab-local-{first_id}"))
                .is_some()
        );
        window.click("new-local-terminal", app);
        window.render_frame(app);
        let shell = view.read(app);
        assert_eq!(shell.terminal_tabs.len(), 2);
        assert!(
            shell
                .terminal_tabs
                .iter()
                .all(|tab| tab.kind == TerminalKind::Local)
        );
        assert_eq!(
            shell.active_terminal,
            shell.terminal_tabs.last().map(|tab| tab.id)
        );
        window.click("close-terminal-session", app);
        window.render_frame(app);
        assert_eq!(view.read(app).terminal_tabs.len(), 1);
        window.click("close-terminal-session", app);
        window.render_frame(app);
        let shell = view.read(app);
        assert!(shell.terminal_tabs.is_empty());
        assert_eq!(shell.active_terminal, None);
    });
}

#[gpui_kit::test]
fn terminal_cwd_chip_routes_ssh_session_to_file_workbench(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let created = runtime
        .create_node_blocking(MachineInput {
            name: Some("cwd-node".to_owned()),
            host: Some("127.0.0.1".to_owned()),
            port: Some(1),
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
            let mut emulator = TerminalEmulator::new(TerminalConfig {
                size: TerminalSize::new(80, 12).expect("size"),
                scrollback: 500,
            })
            .expect("emulator");
            emulator.feed(b"\x1b]7;file://edge/srv/app\x07ops@edge:/srv/app$ ");
            let snapshot = emulator.snapshot();
            let focus = cx.focus_handle();
            shell.terminal_tabs.push(LiveTerminal {
                id: 41,
                node_id: node_id.clone(),
                node_name: "cwd-node".to_owned(),
                endpoint: "ops@127.0.0.1:1".to_owned(),
                kind: TerminalKind::Ssh,
                emulator,
                snapshot,
                scroll_remainder: 0.,
                session: None,
                telnet_session: None,
                local_session: None,
                local_spec: None,
                status: TerminalStatus::Connected,
                focus,
                grid_bounds: Default::default(),
                selection: None,
                search: None,
                command_drawer_open: false,
                pending_commands: Vec::new(),
                output_log: String::new(),
                output_log_chars: 0,
                output_log_truncated: false,
                output_tail: String::new(),
                sensitive_prompt_active: false,
                auth_prompt: None,
                session_generation: 0,
            });
            shell.active_terminal = Some(41);
            shell.model.select_section(AppSection::Terminal);
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("terminal-cwd-chip").is_some());
        assert!(window.try_find("terminal-cwd-footer").is_some());
        window.click("terminal-cwd-chip", app);
        window.render_frame(app);
        let shell = view.read(app);
        assert_eq!(shell.model.active_section, AppSection::Files);
        let browser = shell.file_browser.as_ref().expect("file browser");
        assert_eq!(browser.node_id, node_id);
        assert_eq!(browser.path, "/srv/app");
        assert!(shell.model.activity.contains("/srv/app"));
    });
}

#[gpui_kit::test]
fn local_terminal_cwd_chip_copies_and_displays_path(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            let mut emulator = TerminalEmulator::new(TerminalConfig {
                size: TerminalSize::new(80, 12).expect("size"),
                scrollback: 500,
            })
            .expect("emulator");
            emulator.feed(b"\x1b]7;file://localhost/tmp/orbit-local-dir\x07local$ ");
            let snapshot = emulator.snapshot();
            let focus = cx.focus_handle();
            shell.terminal_tabs.push(LiveTerminal {
                id: 77,
                node_id: "local-77".to_owned(),
                node_name: "本地 · sh".to_owned(),
                endpoint: "本地 PTY".to_owned(),
                kind: TerminalKind::Local,
                emulator,
                snapshot,
                scroll_remainder: 0.,
                session: None,
                telnet_session: None,
                local_session: None,
                local_spec: None,
                status: TerminalStatus::Connected,
                focus,
                grid_bounds: Default::default(),
                selection: None,
                search: None,
                command_drawer_open: false,
                pending_commands: Vec::new(),
                output_log: String::new(),
                output_log_chars: 0,
                output_log_truncated: false,
                output_tail: String::new(),
                sensitive_prompt_active: false,
                auth_prompt: None,
                session_generation: 0,
            });
            shell.active_terminal = Some(77);
            shell.model.select_section(AppSection::Terminal);
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("terminal-cwd-chip").is_some());
        assert!(window.try_find("terminal-cwd-open").is_some());
        assert!(window.try_find("terminal-cwd-footer").is_some());
        window.click("terminal-cwd-chip", app);
        assert_eq!(
            app.read_from_clipboard().and_then(|item| item.text()),
            Some("/tmp/orbit-local-dir".to_owned())
        );
        assert!(
            view.read(app)
                .model
                .activity
                .contains("/tmp/orbit-local-dir")
        );
        assert_eq!(view.read(app).model.active_section, AppSection::Terminal);
    });
}

#[gpui_kit::test]
fn command_block_drawer_copies_reruns_pauses_and_marks_truncation(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            let mut emulator = TerminalEmulator::new(TerminalConfig {
                size: TerminalSize::new(80, 14).expect("size"),
                scrollback: 500,
            })
            .expect("emulator");
            emulator.feed(
                b"\x1b]7;file://host/srv/app\x07\x1b]133;A\x07\x1b]133;B\x07\x1b]133;E;echo hello\x07\x1b]133;C\x07hello output\r\n\x1b]133;D;0\x07\x1b]133;A\x07",
            );
            let snapshot = emulator.snapshot();
            assert_eq!(snapshot.command_blocks.len(), 1);
            assert_eq!(snapshot.command_blocks[0].command, "echo hello");
            assert_eq!(snapshot.command_blocks[0].output, "hello output");
            let focus = cx.focus_handle();
            shell.terminal_tabs.push(LiveTerminal {
                id: 51,
                node_id: "local-51".to_owned(),
                node_name: "本地 · sh".to_owned(),
                endpoint: "本地 PTY".to_owned(),
                kind: TerminalKind::Local,
                emulator,
                snapshot,
                scroll_remainder: 0.,
                session: None,
                telnet_session: None,
                local_session: None,
                local_spec: None,
                status: TerminalStatus::Connected,
                focus,
                grid_bounds: Default::default(),
                selection: None,
                search: None,
                command_drawer_open: false,
                pending_commands: Vec::new(),
                output_log: String::new(),
                output_log_chars: 0,
                output_log_truncated: false,
                output_tail: String::new(),
                sensitive_prompt_active: false,
                auth_prompt: None,
                session_generation: 0,
            });
            shell.active_terminal = Some(51);
            shell.model.select_section(AppSection::Terminal);
            cx.notify();
        });
        window.render_frame(app);
        window.click("terminal-command-drawer-toggle", app);
        window.render_frame(app);
        assert!(window.try_find("terminal-command-drawer").is_some());
        assert!(window.try_find("terminal-command-block-1").is_some());
        assert!(window.try_find("terminal-command-copy-command-1").is_some());
        assert!(window.try_find("terminal-command-copy-output-1").is_some());
        assert!(window.try_find("terminal-command-rerun-latest").is_some());

        window.click("terminal-command-copy-command-1", app);
        assert_eq!(
            app.read_from_clipboard().and_then(|item| item.text()),
            Some("echo hello".to_owned())
        );
        window.click("terminal-command-copy-output-1", app);
        assert_eq!(
            app.read_from_clipboard().and_then(|item| item.text()),
            Some("hello output".to_owned())
        );
        window.click("terminal-command-rerun-latest", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app).terminal_tabs[0].pending_commands,
            vec!["echo hello\r".to_owned()]
        );

        window.click("terminal-history-pause", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_tabs[0].emulator.history_paused());
        assert!(window.try_find("terminal-history-paused-banner").is_some());
        assert!(window.try_find("terminal-history-paused-indicator").is_some());
        window.click("terminal-history-pause", app);
        window.render_frame(app);
        assert!(!view.read(app).terminal_tabs[0].emulator.history_paused());

        view.update(app, |shell, cx| {
            let live = shell.terminal_tabs.first_mut().expect("live tab");
            let block = live
                .snapshot
                .command_blocks
                .first_mut()
                .expect("finalized block");
            block.command_truncated = true;
            block.output_truncated = true;
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("terminal-command-command-truncated-1").is_some());
        assert!(window.try_find("terminal-command-output-truncated-1").is_some());
        view.update(app, |shell, cx| {
            shell.rerun_latest_terminal_command(51, cx);
        });
        assert!(view.read(app).model.activity.contains("截断"));
    });
}

#[gpui_kit::test]
fn terminal_auth_prompt_renders_fields_and_never_writes_answers_to_logs(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|_, app| {
        view.update(app, |shell, cx| {
            let mut emulator = TerminalEmulator::new(TerminalConfig {
                size: TerminalSize::new(80, 12).expect("size"),
                scrollback: 500,
            })
            .expect("emulator");
            emulator.feed(b"auth pending\r\n");
            let snapshot = emulator.snapshot();
            let mut prompt = TerminalAuthPromptUi::new(TerminalAuthPrompt {
                id: 7,
                prompts: vec![
                    TerminalAuthPromptField {
                        prompt: "Password: ".to_owned(),
                        echo: false,
                    },
                    TerminalAuthPromptField {
                        prompt: "OTP code: ".to_owned(),
                        echo: true,
                    },
                ],
            });
            prompt.answers[0] = SecretString::from("hidden-auth-answer");
            shell.terminal_tabs.push(LiveTerminal {
                id: 9,
                node_id: "mfa-node".to_owned(),
                node_name: "mfa-node".to_owned(),
                endpoint: "ops@mfa-node:22".to_owned(),
                kind: TerminalKind::Ssh,
                emulator,
                snapshot,
                scroll_remainder: 0.,
                session: None,
                telnet_session: None,
                local_session: None,
                local_spec: None,
                status: TerminalStatus::Connecting,
                focus: cx.focus_handle(),
                grid_bounds: Default::default(),
                selection: None,
                search: None,
                command_drawer_open: false,
                pending_commands: Vec::new(),
                output_log: "auth pending\n".to_owned(),
                output_log_chars: "auth pending\n".chars().count(),
                output_log_truncated: false,
                output_tail: String::new(),
                sensitive_prompt_active: false,
                auth_prompt: Some(prompt),
                session_generation: 0,
            });
            shell.active_terminal = Some(9);
            shell.model.select_section(AppSection::Terminal);
            shell.model.activity.clear();
            cx.notify();
        });
    });

    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("terminal-auth-prompt").is_some());
        assert!(window.try_find("terminal-auth-prompt-field-0").is_some());
        assert!(window.try_find("terminal-auth-prompt-field-1").is_some());
        assert!(window.try_find("terminal-auth-prompt-submit").is_some());
        assert!(window.try_find("terminal-auth-prompt-cancel").is_some());
        {
            let shell = view.read(app);
            let live = &shell.terminal_tabs[0];
            assert!(!live.output_log.contains("hidden-auth-answer"));
            assert!(!live.output_log.contains("Password:"));
            assert!(!shell.model.activity.contains("hidden-auth-answer"));
            assert!(!shell.model.activity.contains("Password:"));
        }

        window.click("terminal-auth-prompt-cancel", app);
        window.render_frame(app);
        let shell = view.read(app);
        assert!(shell.terminal_tabs[0].auth_prompt.is_none());
        assert!(window.try_find("terminal-auth-prompt").is_none());
        assert!(shell.model.activity.contains("已失效"));
        assert!(!shell.model.activity.contains("hidden-auth-answer"));
    });
}

#[cfg(unix)]
#[gpui_kit::test]
fn local_terminal_settings_persist_and_keep_env_out_of_logs(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));
    cx.update(|window, app| {
        window.render_frame(app);
        window.click("open-settings", app);
        window.render_frame(app);
        assert!(window.try_find("settings-local-terminal").is_some());
        window.click("settings-local-terminal", app);
        window.render_frame(app);
        assert!(window.try_find("local-shell-settings-dialog").is_some());
        view.update(app, |shell, cx| {
            let dialog = shell
                .local_terminal_dialog
                .as_ref()
                .expect("local settings dialog");
            dialog
                .shell
                .update(cx, |state, cx| state.set_value("/bin/sh", window, cx));
            dialog
                .cwd
                .update(cx, |state, cx| state.set_value("/tmp", window, cx));
            dialog
                .args
                .update(cx, |state, cx| state.set_value("", window, cx));
            dialog.env.update(cx, |state, cx| {
                state.set_value("API_TOKEN=super-secret-value\nPLAIN=value", window, cx)
            });
            shell.save_local_terminal_settings(cx);
        });
        window.render_frame(app);
        assert!(view.read(app).local_terminal_dialog.is_none());
    });

    let reopen = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("reopen");
    let settings = reopen.settings_blocking().expect("settings");
    let stored = settings
        .extra
        .get("ui.localTerminal")
        .expect("persisted local terminal settings");
    let text = stored.to_string();
    assert!(text.contains("/bin/sh"), "{text}");
    assert!(text.contains("API_TOKEN"), "{text}");
    assert!(text.contains("super-secret-value"), "{text}");
    assert!(text.contains("\"sensitive\":true"), "{text}");
    let loaded = super::terminal::load_local_terminal_profile(&reopen);
    assert_eq!(loaded.shell, "/bin/sh");
    assert_eq!(loaded.cwd, "/tmp");
    assert_eq!(loaded.env.len(), 2);
    assert!(loaded.env.iter().all(|entry| entry.sensitive));

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-terminal", app);
        window.render_frame(app);
        window.click("new-local-terminal", app);
        window.render_frame(app);
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        cx.executor().advance_clock(Duration::from_millis(40));
        cx.run_until_parked();
        let connected = cx.update(|window, app| {
            window.render_frame(app);
            view.read(app)
                .terminal_tabs
                .first()
                .is_some_and(|tab| matches!(tab.status, TerminalStatus::Connected))
        });
        if connected {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "local terminal with configured env did not connect"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    cx.update(|window, app| {
        window.render_frame(app);
        let shell = view.read(app);
        let tab = shell.terminal_tabs.first().expect("local tab");
        assert!(!shell.model.activity.contains("super-secret-value"));
        assert!(!tab.output_log.contains("super-secret-value"));
        assert!(!tab.output_log.contains("API_TOKEN="));
    });
    let error = super::terminal::parse_local_terminal_env("BAD KEY=top-secret-value")
        .expect_err("invalid env key");
    assert!(error.contains("名称无效"), "{error}");
    assert!(!error.contains("top-secret-value"), "{error}");
}

#[test]
fn terminal_sensitive_prompt_detection_and_preview_modes() {
    assert!(super::terminal::terminal_output_requests_sensitive_pause(
        "[sudo] password for ops:"
    ));
    assert!(super::terminal::terminal_output_requests_sensitive_pause(
        "Password: "
    ));
    assert!(super::terminal::terminal_output_requests_sensitive_pause(
        "Enter passphrase for key '/home/ops/.ssh/id_ed25519':"
    ));
    assert!(super::terminal::terminal_output_requests_sensitive_pause(
        "验证码："
    ));
    assert!(!super::terminal::terminal_output_requests_sensitive_pause(
        "ops@host:~$ ls"
    ));
    assert!(super::terminal::terminal_line_is_shell_prompt(
        "ops@host:/srv/app$ "
    ));
    assert!(!super::terminal::terminal_line_is_shell_prompt(
        "hello world"
    ));
    assert_eq!(
        super::preview_terminal_mode("local"),
        Some(super::PreviewTerminalMode::Local)
    );
    assert_eq!(
        super::preview_terminal_mode("start"),
        Some(super::PreviewTerminalMode::Ssh)
    );
    assert_eq!(super::preview_terminal_mode("unknown"), None);
    let args = super::terminal::parse_local_terminal_args("--login\n\n-i\n");
    assert_eq!(args, vec!["--login".to_owned(), "-i".to_owned()]);
    assert_eq!(
        super::terminal::parse_local_terminal_env("API_TOKEN=abc=def")
            .expect("env")
            .first()
            .map(|entry| (entry.key.as_str(), entry.value.as_str(), entry.sensitive)),
        Some(("API_TOKEN", "abc=def", true))
    );

    let mut emulator = TerminalEmulator::new(TerminalConfig {
        size: TerminalSize::new(80, 12).expect("size"),
        scrollback: 200,
    })
    .expect("emulator");
    emulator.feed(b"\x1b]133;A\x07\x1b]133;B\x07echo hi\r\n\x1b]133;C\x07ok\r\n\x1b]133;D;0\x07");
    assert_eq!(emulator.command_blocks().len(), 1);
    let mut output_tail = String::new();
    let mut sensitive_prompt_active = false;
    super::terminal::feed_terminal_output_with_history_guard(
        &mut emulator,
        &mut output_tail,
        &mut sensitive_prompt_active,
        "Password: ",
        b"Password: ",
    );
    assert!(emulator.history_paused());
    assert!(sensitive_prompt_active);
    super::terminal::feed_terminal_output_with_history_guard(
        &mut emulator,
        &mut output_tail,
        &mut sensitive_prompt_active,
        "super-secret\r\n",
        b"super-secret\r\n",
    );
    assert_eq!(emulator.command_blocks().len(), 1);
    super::terminal::feed_terminal_output_with_history_guard(
        &mut emulator,
        &mut output_tail,
        &mut sensitive_prompt_active,
        "ops@host:~$ ",
        b"ops@host:~$ ",
    );
    assert!(!emulator.history_paused());
    assert!(!sensitive_prompt_active);
    assert_eq!(emulator.command_blocks().len(), 1);
}

#[cfg(unix)]
#[gpui_kit::test]
fn local_terminal_exit_reports_closed_and_reconnect_restarts_pty(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    view.update(cx, |shell, _| {
        shell.local_terminal_profile = LocalTerminalProfile {
            shell: "/bin/sh".to_owned(),
            args: vec![
                "-c".to_owned(),
                "printf 'local-exit-ok\\n'; exit 3".to_owned(),
            ],
            ..LocalTerminalProfile::default()
        };
    });
    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-terminal", app);
        window.render_frame(app);
        window.click("new-local-terminal", app);
        window.render_frame(app);
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        cx.executor().advance_clock(Duration::from_millis(40));
        cx.run_until_parked();
        let closed = cx.update(|window, app| {
            window.render_frame(app);
            view.read(app).terminal_tabs.first().is_some_and(|tab| {
                matches!(tab.status, TerminalStatus::Closed)
                    && tab.output_log.contains("local-exit-ok")
            })
        });
        if closed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "local terminal never reported exited state"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(window.try_find("reconnect-terminal").is_some());
        window.click("reconnect-terminal", app);
        window.render_frame(app);
        let shell = view.read(app);
        assert_eq!(shell.terminal_tabs.len(), 1);
        assert_eq!(shell.terminal_tabs[0].kind, TerminalKind::Local);
        assert!(shell.terminal_tabs[0].session_generation >= 2);
        window.click("close-terminal-session", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_tabs.is_empty());
    });
}

#[gpui_kit::test]
fn sync_preview_supports_provider_fields_target_crud_and_simulated_sync(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    assert_eq!(super::preview_section("sync"), Some(AppSection::Sync));

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-sync", app);
        window.render_frame(app);
        assert_eq!(view.read(app).model.active_section, AppSection::Sync);
        assert!(window.try_find("sync-view").is_some());
        assert!(window.try_find("sync-preview-banner").is_some());
        assert!(window.try_find("sync-target-new").is_some());
        assert!(window.try_find("managed-backup-create").is_some());
        assert_eq!(view.read(app).sync_workbench.targets.len(), 7);
        assert_eq!(view.read(app).sync_workbench.backups.len(), 3);
        assert!(
            view.read(app)
                .palette_commands("云同步")
                .iter()
                .any(|command| command.id == "nav-sync")
        );

        // Test connection and immediate sync update visible status without network access.
        window.click("sync-target-test-sync-preview-webdav", app);
        window.render_frame(app);
        assert!(matches!(
            view.read(app)
                .sync_workbench
                .connection_states
                .get("sync-preview-webdav"),
            Some(super::sync::SyncConnectionState::Connected(_))
        ));
        let before = view.read(app).sync_workbench.targets[0]
            .last_synced_at
            .expect("preview timestamp");
        window.click("sync-target-run-sync-preview-webdav", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            let target = &shell.sync_workbench.targets[0];
            assert!(target.last_synced_at.is_some_and(|at| at >= before));
            assert_eq!(target.last_conflicts, Some(1));
            assert!(
                target
                    .last_result
                    .as_deref()
                    .is_some_and(|result| result.contains("双向完成"))
            );
            assert!(
                shell
                    .sync_workbench
                    .notice
                    .as_deref()
                    .is_some_and(|notice| notice.contains("未访问远端"))
            );
        }

        // New target modal validates all provider layouts, mode, scope defaults and flags.
        window.click("sync-target-new", app);
        window.render_frame(app);
        assert!(window.try_find("sync-target-dialog").is_some());
        assert!(window.try_find("sync-provider-endpoint").is_some());
        {
            let editor = view
                .read(app)
                .sync_workbench
                .editor
                .as_ref()
                .expect("sync editor");
            assert_eq!(editor.kind, SyncProviderKind::WebDav);
            assert_eq!(editor.mode, SyncMode::Bidirectional);
            assert!(editor.enabled);
            assert!(!editor.scopes.credentials);
            assert!(editor.scopes.machines);
        }
        window.click("sync-provider-github-gist", app);
        window.render_frame(app);
        assert!(window.try_find("sync-gist-token").is_some());
        assert!(window.try_find("sync-gist-filename").is_some());
        window.click("sync-provider-s3", app);
        window.render_frame(app);
        assert!(window.try_find("sync-s3-endpoint").is_some());
        assert!(window.try_find("sync-s3-bucket").is_some());
        assert!(window.try_find("sync-s3-secret-key").is_some());
        window.click("sync-provider-webdav", app);
        window.render_frame(app);
        window.click("sync-mode-push-only", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app)
                .sync_workbench
                .editor
                .as_ref()
                .expect("editor")
                .mode,
            SyncMode::PushOnly
        );
        window.click("sync-target-enabled", app);
        window.render_frame(app);
        assert!(
            !view
                .read(app)
                .sync_workbench
                .editor
                .as_ref()
                .expect("editor")
                .enabled
        );
        window.click("sync-target-enabled", app);
        window.render_frame(app);
        view.update(app, |shell, cx| {
            shell.toggle_sync_editor_scope(super::sync::SyncScopeKey::Credentials, cx);
        });
        window.render_frame(app);
        assert!(
            view.read(app)
                .sync_workbench
                .editor
                .as_ref()
                .expect("editor")
                .scopes
                .credentials
        );
        view.update(app, |shell, cx| {
            shell.toggle_sync_editor_scope(super::sync::SyncScopeKey::Credentials, cx);
        });
        window.render_frame(app);
        assert!(
            !view
                .read(app)
                .sync_workbench
                .editor
                .as_ref()
                .expect("editor")
                .scopes
                .credentials
        );

        view.update(app, |shell, cx| {
            let editor = shell.sync_workbench.editor.as_ref().expect("editor");
            editor
                .name
                .update(cx, |state, cx| state.set_value("内网 WebDAV", window, cx));
            editor.webdav_endpoint.update(cx, |state, cx| {
                state.set_value("https://dav.internal/orbitdesk.json", window, cx)
            });
            editor
                .webdav_username
                .update(cx, |state, cx| state.set_value("ops", window, cx));
            editor
                .webdav_password
                .update(cx, |state, cx| state.set_value("dav-password", window, cx));
            editor
                .passphrase
                .update(cx, |state, cx| state.set_value("sync-pass-123", window, cx));
            editor
                .passphrase_confirm
                .update(cx, |state, cx| state.set_value("sync-pass-123", window, cx));
        });
        window.click("sync-target-submit", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            assert!(shell.sync_workbench.editor.is_none());
            assert_eq!(shell.sync_workbench.targets.len(), 8);
            let created = shell
                .sync_workbench
                .targets
                .iter()
                .find(|target| target.name == "内网 WebDAV")
                .expect("created target");
            assert_eq!(created.mode, SyncMode::PushOnly);
            assert!(created.enabled);
            assert!(!created.scopes.credentials);
            match &created.provider {
                SyncProviderConfig::WebDav {
                    endpoint,
                    username,
                    password,
                    allow_insecure_http,
                    timeout_secs,
                } => {
                    assert_eq!(endpoint, "https://dav.internal/orbitdesk.json");
                    assert_eq!(username.as_deref(), Some("ops"));
                    assert_eq!(password.as_deref(), Some("dav-password"));
                    assert!(!allow_insecure_http);
                    assert_eq!(*timeout_secs, 30);
                }
                other => panic!("unexpected provider: {other:?}"),
            }
        }

        // Editing with blank secrets keeps them; mismatched passphrases are rejected.
        window.click("sync-target-edit-sync-preview-webdav", app);
        window.render_frame(app);
        view.update(app, |shell, cx| {
            let editor = shell.sync_workbench.editor.as_ref().expect("edit");
            editor.passphrase.update(cx, |state, cx| {
                state.set_value("changed-pass-1", window, cx)
            });
            editor.passphrase_confirm.update(cx, |state, cx| {
                state.set_value("changed-pass-2", window, cx)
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
                .is_some_and(|error| error.contains("口令不一致"))
        );
        view.update(app, |shell, cx| {
            let editor = shell.sync_workbench.editor.as_ref().expect("edit");
            editor.name.update(cx, |state, cx| {
                state.set_value("个人 WebDAV（已更新）", window, cx)
            });
            editor
                .passphrase
                .update(cx, |state, cx| state.set_value("", window, cx));
            editor
                .passphrase_confirm
                .update(cx, |state, cx| state.set_value("", window, cx));
        });
        window.click("sync-target-submit", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            let edited = shell
                .sync_workbench
                .targets
                .iter()
                .find(|target| target.id == "sync-preview-webdav")
                .expect("edited target");
            assert_eq!(edited.name, "个人 WebDAV（已更新）");
            assert_eq!(edited.passphrase, "preview-sync-passphrase");
            match &edited.provider {
                SyncProviderConfig::WebDav { password, .. } => {
                    assert_eq!(password.as_deref(), Some("preview-webdav-password"));
                }
                other => panic!("unexpected provider: {other:?}"),
            }
        }

        window.click("sync-target-delete-sync-preview-webdav", app);
        window.render_frame(app);
        assert!(
            window
                .try_find("sync-target-delete-confirm-sync-preview-webdav")
                .is_some()
        );
        window.click("sync-target-delete-confirm-sync-preview-webdav", app);
        window.render_frame(app);
        assert_eq!(view.read(app).sync_workbench.targets.len(), 7);
        assert!(
            view.read(app)
                .sync_workbench
                .targets
                .iter()
                .all(|target| target.id != "sync-preview-webdav")
        );
    });
}

#[gpui_kit::test]
fn sync_preview_manages_encrypted_backups_policy_and_confirmation(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-sync", app);
        window.render_frame(app);
        assert!(window.try_find("managed-backup-list").is_some());
        assert!(window.try_find("managed-backup-policy-count").is_some());
        assert_eq!(view.read(app).sync_workbench.policy.max_count, 20);
        assert_eq!(view.read(app).sync_workbench.policy.max_age_days, 90);

        // Default preview data contains one backup older than 90 days.
        window.click("managed-backup-prune", app);
        window.render_frame(app);
        assert_eq!(view.read(app).sync_workbench.backups.len(), 2);
        assert!(
            view.read(app)
                .sync_workbench
                .notice
                .as_deref()
                .is_some_and(|notice| notice.contains("清理 1 份"))
        );

        // Managed backup confirmation validates both password fields before creating.
        window.click("managed-backup-create", app);
        window.render_frame(app);
        assert!(window.try_find("managed-backup-dialog").is_some());
        assert!(window.try_find("managed-backup-preview").is_some());
        let (password, confirm) = {
            let dialog = view.read(app).backup_dialog.as_ref().expect("dialog");
            (dialog.password.clone(), dialog.confirm.clone())
        };
        password.update(app, |state, cx| {
            state.set_value("backup-pass-123", window, cx)
        });
        confirm.update(app, |state, cx| {
            state.set_value("backup-pass-456", window, cx)
        });
        window.click("managed-backup-submit", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .backup_dialog
                .as_ref()
                .and_then(|dialog| dialog.error.as_deref())
                .is_some_and(|error| error.contains("不一致"))
        );
        assert_eq!(view.read(app).sync_workbench.backups.len(), 2);
        confirm.update(app, |state, cx| {
            state.set_value("backup-pass-123", window, cx)
        });
        window.click("managed-backup-submit", app);
        window.render_frame(app);
        assert_eq!(view.read(app).sync_workbench.backups.len(), 3);
        assert!(window.try_find("managed-backup-status").is_some());
        assert!(
            view.read(app)
                .backup_dialog
                .as_ref()
                .and_then(|dialog| dialog.status.as_deref())
                .is_some_and(|status| status.contains("已创建托管加密备份"))
        );
        window.click("managed-backup-close", app);
        window.render_frame(app);
        assert!(view.read(app).backup_dialog.is_none());

        // Restore uses the same confirmation flow and closes after the simulated result.
        window.click("managed-backup-restore-0", app);
        window.render_frame(app);
        assert!(window.try_find("managed-backup-dialog").is_some());
        assert!(window.try_find("managed-backup-selected-name").is_some());
        let password = view
            .read(app)
            .backup_dialog
            .as_ref()
            .expect("restore dialog")
            .password
            .clone();
        password.update(app, |state, cx| {
            state.set_value("backup-pass-123", window, cx)
        });
        window.click("managed-backup-submit", app);
        window.render_frame(app);
        assert!(view.read(app).backup_dialog.is_none());
        assert!(
            view.read(app)
                .sync_workbench
                .notice
                .as_deref()
                .is_some_and(|notice| notice.contains("模拟恢复托管备份"))
        );
        assert_eq!(view.read(app).sync_workbench.backups.len(), 3);

        window.click("managed-backup-delete-0", app);
        window.render_frame(app);
        window.click("managed-backup-delete-confirm", app);
        window.render_frame(app);
        assert_eq!(view.read(app).sync_workbench.backups.len(), 2);

        // Invalid policy is rejected without mutating the stored preview policy.
        let (count, gib, days) = {
            let workbench = &view.read(app).sync_workbench;
            (
                workbench.policy_count_input.clone().expect("count"),
                workbench.policy_gib_input.clone().expect("gib"),
                workbench.policy_days_input.clone().expect("days"),
            )
        };
        count.update(app, |state, cx| state.set_value("0", window, cx));
        window.click("managed-backup-policy-save", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .sync_workbench
                .error
                .as_deref()
                .is_some_and(|error| error.contains("保留数量"))
        );
        assert_eq!(view.read(app).sync_workbench.policy.max_count, 20);

        count.update(app, |state, cx| state.set_value("1", window, cx));
        gib.update(app, |state, cx| state.set_value("0.01", window, cx));
        days.update(app, |state, cx| state.set_value("365", window, cx));
        window.click("managed-backup-policy-save", app);
        window.render_frame(app);
        assert_eq!(view.read(app).sync_workbench.policy.max_count, 1);
        assert_eq!(view.read(app).sync_workbench.policy.max_age_days, 365);
        assert!(view.read(app).sync_workbench.error.is_none());
        window.click("managed-backup-prune", app);
        window.render_frame(app);
        assert_eq!(view.read(app).sync_workbench.backups.len(), 1);
    });
}

#[gpui_kit::test]
fn sync_runtime_saves_encrypted_target_and_manages_real_backups(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    runtime
        .create_node_blocking(MachineInput {
            name: Some("Sync Runtime Node".to_owned()),
            host: Some("192.0.2.30".to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("node-secret")),
            ..MachineInput::default()
        })
        .expect("create node");
    let handle = runtime.clone();
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-sync", app);
        window.render_frame(app);
        assert!(!view.read(app).sync_workbench.preview);
        assert!(view.read(app).sync_workbench.targets.is_empty());
        assert!(view.read(app).sync_workbench.backups.is_empty());
        assert!(window.try_find("managed-backup-empty").is_some());
        assert_eq!(
            view.read(app).sync_workbench.directory_label,
            temp.path().join("backups").display().to_string()
        );

        window.click("sync-target-new", app);
        window.render_frame(app);
        view.update(app, |shell, cx| {
            let editor = shell.sync_workbench.editor.as_ref().expect("editor");
            editor
                .name
                .update(cx, |state, cx| state.set_value("真实 WebDAV", window, cx));
            editor.webdav_endpoint.update(cx, |state, cx| {
                state.set_value("https://dav.example.com/workspace.json", window, cx)
            });
            editor
                .webdav_username
                .update(cx, |state, cx| state.set_value("ops", window, cx));
            editor.webdav_password.update(cx, |state, cx| {
                state.set_value("webdav-super-secret", window, cx)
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
        let target = view
            .read(app)
            .sync_workbench
            .targets
            .first()
            .cloned()
            .expect("saved target");
        assert_eq!(target.name, "真实 WebDAV");
        let encoded = handle
            .settings_blocking()
            .expect("settings")
            .extra
            .get("sync.targetsEnc")
            .and_then(serde_json::Value::as_str)
            .expect("encrypted setting")
            .to_owned();
        assert!(!encoded.contains("webdav-super-secret"));
        assert!(!encoded.contains("sync-pass-123"));
        assert_eq!(
            handle.list_sync_targets_blocking().expect("targets").len(),
            1
        );

        window.click(format!("sync-target-delete-{}", target.id), app);
        window.render_frame(app);
        window.click(format!("sync-target-delete-confirm-{}", target.id), app);
        window.render_frame(app);
        assert!(view.read(app).sync_workbench.targets.is_empty());
        assert!(
            handle
                .list_sync_targets_blocking()
                .expect("targets")
                .is_empty()
        );

        // Managed backup creation runs through the shared encrypted backup dialog.
        window.click("managed-backup-create", app);
        window.render_frame(app);
        assert!(window.try_find("managed-backup-dialog").is_some());
        let (password, confirm) = {
            let dialog = view.read(app).backup_dialog.as_ref().expect("dialog");
            (dialog.password.clone(), dialog.confirm.clone())
        };
        password.update(app, |state, cx| {
            state.set_value("managed-pass-123", window, cx)
        });
        confirm.update(app, |state, cx| {
            state.set_value("managed-pass-123", window, cx)
        });
        window.click("managed-backup-submit", app);
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(25);
    loop {
        cx.run_until_parked();
        let finished = cx.update(|_, app| {
            view.read(app).backup_dialog.as_ref().is_some_and(|dialog| {
                !dialog.busy
                    && dialog
                        .status
                        .as_deref()
                        .unwrap_or_default()
                        .contains("已创建托管加密备份")
            })
        });
        if finished {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "managed backup creation timed out"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    cx.update(|window, app| {
        window.render_frame(app);
        assert_eq!(view.read(app).sync_workbench.backups.len(), 1);
        assert_eq!(handle.list_managed_backups_blocking().unwrap().len(), 1);
        assert!(window.try_find("managed-backup-status").is_some());
        window.click("managed-backup-close", app);
        window.render_frame(app);
    });

    let second = handle
        .create_managed_backup_blocking("managed-pass-123")
        .expect("second managed backup");
    view.update(cx, |shell, _| {
        shell.sync_workbench.reload_from_runtime(&handle);
    });
    cx.update(|window, app| {
        window.render_frame(app);
        assert_eq!(view.read(app).sync_workbench.backups.len(), 2);
        let (count, gib, days) = {
            let workbench = &view.read(app).sync_workbench;
            (
                workbench.policy_count_input.clone().expect("count"),
                workbench.policy_gib_input.clone().expect("gib"),
                workbench.policy_days_input.clone().expect("days"),
            )
        };
        count.update(app, |state, cx| state.set_value("1", window, cx));
        gib.update(app, |state, cx| state.set_value("0.01", window, cx));
        days.update(app, |state, cx| state.set_value("30", window, cx));
        window.click("managed-backup-policy-save", app);
        window.render_frame(app);
        assert_eq!(
            handle
                .managed_backup_policy_blocking()
                .expect("policy")
                .max_count,
            1
        );
        window.click("managed-backup-prune", app);
        window.render_frame(app);
        assert_eq!(view.read(app).sync_workbench.backups.len(), 1);
        assert_eq!(view.read(app).sync_workbench.backups[0].name, second.name);
        assert!(
            view.read(app)
                .sync_workbench
                .notice
                .as_deref()
                .is_some_and(|notice| notice.contains("清理 1 份"))
        );

        window.click("managed-backup-restore-0", app);
        window.render_frame(app);
        let password = view
            .read(app)
            .backup_dialog
            .as_ref()
            .expect("managed restore dialog")
            .password
            .clone();
        password.update(app, |state, cx| {
            state.set_value("managed-pass-123", window, cx)
        });
        window.click("managed-backup-submit", app);
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        cx.run_until_parked();
        let restored = cx.update(|_, app| {
            let shell = view.read(app);
            shell.backup_dialog.is_none() && shell.model.activity.contains("已恢复托管备份")
        });
        if restored {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "managed backup restore timed out"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    cx.update(|window, app| {
        window.render_frame(app);
        {
            let shell = view.read(app);
            assert!(
                shell
                    .model
                    .nodes
                    .iter()
                    .any(|node| node.name == "Sync Runtime Node")
            );
            assert_eq!(shell.sync_workbench.backups.len(), 1);
            assert!(shell.model.activity.contains("恢复前快照"));
        }
        window.click("managed-backup-delete-0", app);
        window.render_frame(app);
        window.click("managed-backup-delete-confirm", app);
        window.render_frame(app);
        assert!(view.read(app).sync_workbench.backups.is_empty());
        assert!(handle.list_managed_backups_blocking().unwrap().is_empty());
    });
}

#[test]
fn remote_desktop_png_coordinates_buttons_and_keysyms_map_safely() {
    let rgba = [255, 0, 0, 255, 0, 255, 0, 255];
    let png = super::remote_desktop::encode_rgba_png(2, 1, &rgba).expect("png");
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&png[12..16], b"IHDR");
    assert_eq!(
        u32::from_be_bytes(png[16..20].try_into().expect("width")),
        2
    );
    assert_eq!(
        u32::from_be_bytes(png[20..24].try_into().expect("height")),
        1
    );
    assert!(super::remote_desktop::encode_rgba_png(2, 1, &rgba[..4]).is_err());
    assert!(super::remote_desktop::encode_rgba_png(0, 1, &[]).is_err());

    let bounds = Bounds {
        origin: point(px(10.), px(20.)),
        size: size(px(200.), px(100.)),
    };
    let (origin_x, origin_y, width, height) =
        super::remote_desktop::remote_desktop_surface_metrics(bounds, 16, 9, true, 100)
            .expect("fit metrics");
    assert!((width - 177.7778).abs() < 0.05, "width={width}");
    assert!((height - 100.0).abs() < 0.05, "height={height}");
    assert!((origin_x - 21.1111).abs() < 0.05, "origin_x={origin_x}");
    assert!((origin_y - 20.0).abs() < 0.05, "origin_y={origin_y}");
    assert_eq!(
        super::remote_desktop::remote_desktop_pointer_coordinates(
            bounds,
            point(px(origin_x + width / 2.0), px(origin_y + height / 2.0)),
            16,
            9,
            true,
            100,
        ),
        Some((8, 4))
    );
    let (actual_x, actual_y, actual_width, actual_height) =
        super::remote_desktop::remote_desktop_surface_metrics(bounds, 16, 9, false, 50)
            .expect("actual metrics");
    assert!((actual_width - 8.0).abs() < 0.01);
    assert!((actual_height - 4.5).abs() < 0.01);
    assert!((actual_x - 106.0).abs() < 0.01);
    assert!((actual_y - 67.75).abs() < 0.01);
    assert!(
        super::remote_desktop::remote_desktop_pointer_coordinates(
            bounds,
            point(px(10.), px(20.)),
            16,
            9,
            false,
            50,
        )
        .is_none()
    );

    assert_eq!(
        super::remote_desktop::remote_desktop_button_mask(gpui_kit::MouseButton::Left, true,),
        1
    );
    assert_eq!(
        super::remote_desktop::remote_desktop_button_mask(gpui_kit::MouseButton::Middle, true,),
        2
    );
    assert_eq!(
        super::remote_desktop::remote_desktop_button_mask(gpui_kit::MouseButton::Right, true,),
        4
    );
    assert_eq!(
        super::remote_desktop::remote_desktop_button_mask(gpui_kit::MouseButton::Left, false,),
        0
    );
    let up = gpui_kit::ScrollEvent {
        delta: ScrollDelta::Lines(point(0., 1.)),
        ..Default::default()
    };
    assert_eq!(
        super::remote_desktop::remote_desktop_scroll_steps(&up),
        (1, 0x08)
    );
    let down = gpui_kit::ScrollEvent {
        delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
        ..Default::default()
    };
    assert_eq!(
        super::remote_desktop::remote_desktop_scroll_steps(&down),
        (3, 0x10)
    );

    let plain = Modifiers::default();
    for (key, character, expected) in [
        ("a", Some("a"), 0x61_u32),
        ("left", None, 0xff51),
        ("ctrl", None, 0xffe3),
        ("é", Some("é"), 0xe9),
        ("😀", Some("😀"), 0x0101_f600),
    ] {
        let event = KeyDownEvent {
            keystroke: stroke(key, character, plain),
            is_held: false,
            prefer_character_input: false,
        };
        assert_eq!(
            super::remote_desktop::remote_desktop_key_to_keysym(&event),
            Some(expected),
            "key={key}"
        );
    }
}

#[gpui_kit::test]
fn remote_desktop_preview_manages_targets_and_ssh_node_choice(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-remote-desktop", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app).model.active_section,
            AppSection::RemoteDesktop
        );
        assert!(window.try_find("remote-desktop-view").is_some());
        assert!(window.try_find("remote-desktop-preview-banner").is_some());
        assert!(window.try_find("remote-desktop-empty").is_none());
        assert!(window.try_find("remote-desktop-idle").is_some());
        assert_eq!(view.read(app).remote_desktop.targets.len(), 2);
        assert!(
            view.read(app)
                .palette_commands("远程桌面")
                .iter()
                .any(|command| command.id == "nav-remote-desktop")
        );

        window.click("remote-desktop-test-desktop-preview-linux", app);
        window.render_frame(app);
        assert!(matches!(
            view.read(app)
                .remote_desktop
                .test_states
                .get("desktop-preview-linux"),
            Some(super::remote_desktop::RemoteDesktopTestState::Success(_))
        ));

        window.click("remote-desktop-new", app);
        window.render_frame(app);
        assert!(window.try_find("remote-desktop-dialog").is_some());
        assert!(window.try_find("remote-desktop-name").is_some());
        assert!(window.try_find("remote-desktop-host").is_some());
        assert!(window.try_find("remote-desktop-port").is_some());
        assert!(window.try_find("remote-desktop-password").is_some());
        {
            let editor = view
                .read(app)
                .remote_desktop
                .editor
                .as_ref()
                .expect("desktop editor");
            assert!(editor.fit_to_window);
            assert!(!editor.read_only);
            assert!(!editor.clear_password);
        }
        window.click("remote-desktop-node-edge-gateway-01", app);
        window.render_frame(app);
        window.click("remote-desktop-fit-preference", app);
        window.render_frame(app);
        window.click("remote-desktop-readonly-preference", app);
        window.render_frame(app);
        view.update(app, |shell, cx| {
            let editor = shell.remote_desktop.editor.as_ref().expect("editor");
            editor
                .name
                .update(cx, |state, cx| state.set_value("家庭 VNC", window, cx));
            editor
                .host
                .update(cx, |state, cx| state.set_value("192.168.1.20", window, cx));
            editor
                .port
                .update(cx, |state, cx| state.set_value("5902", window, cx));
            editor.password.update(cx, |state, cx| {
                state.set_value("family-vnc-pass", window, cx)
            });
            editor
                .scale_percent
                .update(cx, |state, cx| state.set_value("120", window, cx));
        });
        window.click("remote-desktop-submit", app);
        window.render_frame(app);
        let created = {
            let shell = view.read(app);
            assert!(shell.remote_desktop.editor.is_none());
            assert_eq!(shell.remote_desktop.targets.len(), 3);
            shell
                .remote_desktop
                .targets
                .iter()
                .find(|target| target.name == "家庭 VNC")
                .cloned()
                .expect("created target")
        };
        assert_eq!(created.host, "192.168.1.20");
        assert_eq!(created.port, 5902);
        assert_eq!(created.password.as_deref(), Some("family-vnc-pass"));
        assert_eq!(created.ssh_node_id.as_deref(), Some("edge-gateway-01"));
        assert!(created.read_only);
        assert!(!created.fit_to_window);
        assert_eq!(created.scale_percent, 120);

        window.click(format!("remote-desktop-edit-{}", created.id), app);
        window.render_frame(app);
        {
            let editor = view
                .read(app)
                .remote_desktop
                .editor
                .as_ref()
                .expect("edit dialog");
            assert_eq!(editor.password.read(app).value(), "");
            assert!(!editor.clear_password);
        }
        view.update(app, |shell, cx| {
            let editor = shell.remote_desktop.editor.as_ref().expect("edit dialog");
            editor.name.update(cx, |state, cx| {
                state.set_value("家庭 VNC（已编辑）", window, cx)
            });
        });
        window.click("remote-desktop-submit", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            let edited = shell
                .remote_desktop
                .targets
                .iter()
                .find(|target| target.id == created.id)
                .expect("edited target");
            assert_eq!(edited.name, "家庭 VNC（已编辑）");
            assert_eq!(edited.password.as_deref(), Some("family-vnc-pass"));
        }

        window.click(format!("remote-desktop-edit-{}", created.id), app);
        window.render_frame(app);
        window.click("remote-desktop-clear-password", app);
        window.render_frame(app);
        window.click("remote-desktop-submit", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .remote_desktop
                .targets
                .iter()
                .find(|target| target.id == created.id)
                .is_some_and(|target| target.password.is_none())
        );

        window.click(format!("remote-desktop-delete-{}", created.id), app);
        window.render_frame(app);
        window.click(format!("remote-desktop-delete-confirm-{}", created.id), app);
        window.render_frame(app);
        assert_eq!(view.read(app).remote_desktop.targets.len(), 2);
        assert!(
            view.read(app)
                .remote_desktop
                .targets
                .iter()
                .all(|target| target.name != "家庭 VNC（已编辑）")
        );
    });
}

#[gpui_kit::test]
fn remote_desktop_preview_streams_demo_frame_and_maps_input_lifecycle(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-remote-desktop", app);
        window.render_frame(app);
        window.click("remote-desktop-connect-desktop-preview-linux", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            let desktop = &shell.remote_desktop;
            assert!(desktop.session_active);
            assert_eq!(
                desktop.phase,
                super::remote_desktop::RemoteDesktopPhase::Connected
            );
            assert!(
                desktop
                    .frame_png
                    .as_deref()
                    .is_some_and(|png| png.starts_with(b"\x89PNG\r\n\x1a\n"))
            );
            assert!(desktop.frame_image.is_some());
            assert_eq!(desktop.frame_size, Some((960, 540)));
            assert_eq!(desktop.update_count, 1);
            assert_eq!(
                app.read_from_clipboard().and_then(|item| item.text()),
                Some("OrbitDesk 预览远端剪贴板".to_owned())
            );
        }
        assert!(window.try_find("remote-desktop-session").is_some());
        assert!(window.try_find("remote-desktop-surface").is_some());
        assert!(window.try_find("remote-desktop-frame").is_some());

        window.click_at("remote-desktop-surface", point(px(140.), px(100.)), app);
        window.render_frame(app);
        {
            let desktop = &view.read(app).remote_desktop;
            assert!(desktop.pointer_events >= 2);
            assert_eq!(desktop.pointer_buttons, 0);
            assert!(desktop.pointer_x < 960);
            assert!(desktop.pointer_y < 540);
            assert!(
                desktop
                    .last_input
                    .as_deref()
                    .is_some_and(|input| input.contains("指针"))
            );
        }
        window.press("a", app);
        window.render_frame(app);
        assert!(view.read(app).remote_desktop.key_events >= 2);
        assert!(
            view.read(app)
                .remote_desktop
                .last_input
                .as_deref()
                .is_some_and(|input| input.contains("按键"))
        );
        let wheel_before = view.read(app).remote_desktop.wheel_events;
        window.scroll(
            "remote-desktop-surface",
            ScrollDelta::Lines(point(0., 1.)),
            app,
        );
        window.render_frame(app);
        assert!(view.read(app).remote_desktop.wheel_events > wheel_before);
        assert!(
            view.read(app)
                .remote_desktop
                .last_input
                .as_deref()
                .is_some_and(|input| input.contains("滚轮"))
        );

        window.click("remote-desktop-zoom-in", app);
        window.render_frame(app);
        {
            let active = view
                .read(app)
                .remote_desktop
                .active_target
                .clone()
                .expect("active");
            assert!(!active.fit_to_window);
            assert_eq!(active.scale_percent, 110);
        }
        window.click("remote-desktop-zoom-out", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app)
                .remote_desktop
                .active_target
                .as_ref()
                .expect("active")
                .scale_percent,
            100
        );
        window.click("remote-desktop-fit", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .remote_desktop
                .active_target
                .as_ref()
                .expect("active")
                .fit_to_window
        );

        let pointer_before = view.read(app).remote_desktop.pointer_events;
        window.click("remote-desktop-readonly", app);
        window.render_frame(app);
        window.click_at("remote-desktop-surface", point(px(80.), px(70.)), app);
        window.render_frame(app);
        assert!(view.read(app).remote_desktop.blocked_inputs >= 1);
        assert_eq!(view.read(app).remote_desktop.pointer_events, pointer_before);
        window.click("remote-desktop-readonly", app);
        window.render_frame(app);

        window.click("remote-desktop-fullscreen", app);
        window.render_frame(app);
        assert!(view.read(app).remote_desktop.fullscreen);
        assert!(window.is_fullscreen());
        window.click("remote-desktop-fullscreen", app);
        window.render_frame(app);
        assert!(!view.read(app).remote_desktop.fullscreen);
        assert!(!window.is_fullscreen());

        app.write_to_clipboard(ClipboardItem::new_string("clip text".to_owned()));
        window.click("remote-desktop-send-clipboard", app);
        window.render_frame(app);
        assert_eq!(view.read(app).remote_desktop.sent_clipboard_chars, 9);
        assert!(
            view.read(app)
                .remote_desktop
                .notice
                .as_deref()
                .is_some_and(|notice| notice.contains("9 个剪贴板字符"))
        );
        app.write_to_clipboard(ClipboardItem::new_string("overwrite".to_owned()));
        window.click("remote-desktop-copy-remote", app);
        window.render_frame(app);
        assert_eq!(
            app.read_from_clipboard().and_then(|item| item.text()),
            Some("OrbitDesk 预览远端剪贴板".to_owned())
        );

        let updates_before = view.read(app).remote_desktop.update_count;
        window.click("remote-desktop-refresh", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app).remote_desktop.update_count,
            updates_before + 1
        );
        window.click("remote-desktop-disconnect", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app).remote_desktop.phase,
            super::remote_desktop::RemoteDesktopPhase::Disconnected
        );
        assert!(window.try_find("remote-desktop-overlay").is_some());
        window.click("remote-desktop-reconnect", app);
        window.render_frame(app);
        {
            let desktop = &view.read(app).remote_desktop;
            assert_eq!(
                desktop.phase,
                super::remote_desktop::RemoteDesktopPhase::Connected
            );
            assert_eq!(desktop.reconnect_count, 1);
        }
        window.click("remote-desktop-close", app);
        window.render_frame(app);
        assert!(view.read(app).remote_desktop.active_target.is_none());
        assert!(window.try_find("remote-desktop-idle").is_some());

        window.click("remote-desktop-connect-desktop-preview-linux", app);
        window.render_frame(app);
        assert!(window.try_find("remote-desktop-session").is_some());
        window.click("nav-fleet", app);
        window.render_frame(app);
        assert_eq!(view.read(app).model.active_section, AppSection::Fleet);
        assert!(view.read(app).remote_desktop.active_target.is_none());
        assert!(!view.read(app).remote_desktop.session_active);
    });
}

#[gpui_kit::test]
fn remote_desktop_runtime_saves_encrypted_target_and_releases_on_page_switch(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let handle = runtime.clone();
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));
    let mut saved_id = String::new();

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-remote-desktop", app);
        window.render_frame(app);
        assert!(!view.read(app).remote_desktop.preview);
        assert!(view.read(app).remote_desktop.targets.is_empty());
        assert!(window.try_find("remote-desktop-empty").is_some());

        window.click("remote-desktop-empty-new", app);
        window.render_frame(app);
        view.update(app, |shell, cx| {
            let editor = shell.remote_desktop.editor.as_ref().expect("editor");
            editor
                .name
                .update(cx, |state, cx| state.set_value("本地失败示例", window, cx));
            editor
                .host
                .update(cx, |state, cx| state.set_value("127.0.0.1", window, cx));
            editor
                .port
                .update(cx, |state, cx| state.set_value("1", window, cx));
            editor.password.update(cx, |state, cx| {
                state.set_value("runtime-vnc-secret", window, cx)
            });
        });
        window.click("remote-desktop-submit", app);
        window.render_frame(app);
        let target = view
            .read(app)
            .remote_desktop
            .targets
            .first()
            .cloned()
            .expect("saved target");
        saved_id = target.id.clone();
        assert_eq!(target.name, "本地失败示例");
        assert_eq!(target.port, 1);
        let encoded = handle
            .settings_blocking()
            .expect("settings")
            .extra
            .get("remoteDesktop.targetsEnc")
            .and_then(serde_json::Value::as_str)
            .expect("encrypted setting")
            .to_owned();
        assert!(!encoded.contains("runtime-vnc-secret"));
        assert!(!encoded.contains("本地失败示例"));
        assert!(!encoded.contains("127.0.0.1"));
        assert_eq!(
            handle
                .list_remote_desktop_targets_blocking()
                .expect("targets")
                .len(),
            1
        );

        window.click(format!("remote-desktop-connect-{}", target.id), app);
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(12);
    loop {
        cx.executor().advance_clock(Duration::from_millis(40));
        cx.run_until_parked();
        let failed = cx.update(|_, app| {
            matches!(
                view.read(app).remote_desktop.phase,
                super::remote_desktop::RemoteDesktopPhase::Failed(_)
            )
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "real VNC connection failure was not reported"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    cx.update(|window, app| {
        window.render_frame(app);
        assert!(handle.has_remote_desktop_session_blocking(&saved_id));
        {
            let shell = view.read(app);
            let error = shell
                .remote_desktop
                .error
                .as_deref()
                .expect("desktop error");
            assert!(error.contains("远程桌面"));
            assert!(!error.contains("runtime-vnc-secret"));
            assert!(window.try_find("remote-desktop-error").is_some());
        }
        window.click("nav-fleet", app);
        window.render_frame(app);
        assert!(view.read(app).remote_desktop.active_target.is_none());
    });
    assert!(handle.remote_desktop_session_ids_blocking().is_empty());
}

fn terminal_trigger_test_tab(
    id: u64,
    node_id: &str,
    node_name: &str,
    kind: TerminalKind,
    focus: gpui_kit::FocusHandle,
) -> LiveTerminal {
    let mut emulator = TerminalEmulator::new(TerminalConfig {
        size: TerminalSize::new(80, 12).expect("terminal size"),
        scrollback: 500,
    })
    .expect("terminal emulator");
    emulator.feed(b"trigger test terminal\r\n");
    let snapshot = emulator.snapshot();
    LiveTerminal {
        id,
        node_id: node_id.to_owned(),
        node_name: node_name.to_owned(),
        endpoint: "ops@trigger.example:22".to_owned(),
        kind,
        emulator,
        snapshot,
        scroll_remainder: 0.,
        session: None,
        telnet_session: None,
        local_session: None,
        local_spec: None,
        status: TerminalStatus::Connected,
        focus,
        grid_bounds: Default::default(),
        selection: None,
        search: None,
        command_drawer_open: false,
        pending_commands: Vec::new(),
        output_log: String::new(),
        output_log_chars: 0,
        output_log_truncated: false,
        output_tail: String::new(),
        sensitive_prompt_active: false,
        auth_prompt: None,
        session_generation: 1,
    }
}

fn terminal_trigger_test_rule(
    id: &str,
    pattern: &str,
    actions: Vec<OutputTriggerAction>,
) -> OutputTriggerRule {
    OutputTriggerRule {
        id: id.to_owned(),
        name: id.to_owned(),
        enabled: true,
        pattern: pattern.to_owned(),
        case_insensitive: false,
        actions,
        scope: OutputTriggerScope::default(),
        once: false,
        delay_ms: 0,
        cooldown_ms: 0,
    }
}

#[gpui_kit::test]
fn terminal_trigger_dialog_preview_add_edit_toggle_and_import_export(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-terminal", app);
        window.render_frame(app);
        assert!(window.try_find("terminal-triggers-open").is_some());
        window.click("terminal-triggers-open", app);
        window.render_frame(app);
        assert!(window.try_find("terminal-triggers-dialog").is_some());
        assert!(window.try_find("terminal-trigger-preview-banner").is_some());
        assert!(window.try_find("terminal-trigger-rule-0").is_some());

        window.click("terminal-trigger-new", app);
        window.render_frame(app);
        view.update(app, |shell, cx| {
            let dialog = shell.terminal_triggers.dialog.as_ref().expect("dialog");
            dialog.name_input.update(cx, |state, cx| {
                state.set_value("坏正则", window, cx);
            });
            dialog.pattern_input.update(cx, |state, cx| {
                state.set_value("(", window, cx);
            });
        });
        window.click("terminal-trigger-save", app);
        window.render_frame(app);
        assert!(window.try_find("terminal-trigger-error").is_some());
        assert!(view.read(app).terminal_triggers.dialog.is_some());

        view.update(app, |shell, cx| {
            let dialog = shell.terminal_triggers.dialog.as_ref().expect("dialog");
            dialog.pattern_input.update(cx, |state, cx| {
                state.set_value("ERROR: (.*)", window, cx);
            });
        });
        window.click("terminal-trigger-save", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_triggers.dialog.is_none());
        assert!(
            view.read(app)
                .terminal_triggers
                .rules
                .iter()
                .any(|rule| rule.id == "trigger-1" && rule.name == "坏正则")
        );
        assert!(view.read(app).model.activity.contains("预览模式"));

        let added_index = view
            .read(app)
            .terminal_triggers
            .rules
            .iter()
            .position(|rule| rule.id == "trigger-1")
            .expect("added rule");
        window.click("terminal-triggers-open", app);
        window.render_frame(app);
        window.click(format!("terminal-trigger-toggle-{added_index}"), app);
        window.click("terminal-trigger-save", app);
        window.render_frame(app);
        assert!(
            !view.read(app).terminal_triggers.rules[added_index].enabled,
            "toggle should persist into preview rules"
        );

        window.click("terminal-triggers-open", app);
        window.render_frame(app);
        window.click(format!("terminal-trigger-edit-{added_index}"), app);
        window.render_frame(app);
        view.update(app, |shell, cx| {
            let dialog = shell.terminal_triggers.dialog.as_ref().expect("dialog");
            dialog.pattern_input.update(cx, |state, cx| {
                state.set_value("FATAL: (.*)", window, cx);
            });
            dialog.name_input.update(cx, |state, cx| {
                state.set_value("致命错误", window, cx);
            });
        });
        window.click("terminal-trigger-save", app);
        window.render_frame(app);
        assert_eq!(
            view.read(app).terminal_triggers.rules[added_index].pattern,
            "FATAL: (.*)"
        );
        assert_eq!(
            view.read(app).terminal_triggers.rules[added_index].name,
            "致命错误"
        );
        assert!(
            !view.read(app).terminal_triggers.rules[added_index].enabled,
            "editing must preserve the explicit enabled state"
        );

        window.click("terminal-triggers-open", app);
        window.render_frame(app);
        window.scroll(
            "terminal-triggers-body",
            ScrollDelta::Lines(point(0., -18.)),
            app,
        );
        window.render_frame(app);
        let imported = r#"{
            "version": 1,
            "triggers": [
                {"id":"safe-import","name":"Safe Import","enabled":true,"pattern":"READY","actions":[{"type":"bell"}]},
                {"id":"danger-import","name":"Danger Import","enabled":true,"pattern":"RUN","actions":[{"type":"runLocalCommand","command":"touch /tmp/terminal-trigger-never"}]}
            ]
        }"#;
        view.update(app, |shell, cx| {
            let dialog = shell.terminal_triggers.dialog.as_ref().expect("dialog");
            dialog.json_input.update(cx, |state, cx| {
                state.set_value(imported, window, cx);
            });
        });
        window.click("terminal-trigger-import", app);
        window.render_frame(app);
        {
            let dialog = view
                .read(app)
                .terminal_triggers
                .dialog
                .as_ref()
                .expect("dialog");
            assert_eq!(dialog.draft_rules.len(), 2);
            assert!(dialog.draft_rules[0].enabled);
            assert!(
                !dialog.draft_rules[1].enabled,
                "imported local commands must be disabled by default"
            );
            assert!(dialog.notice.as_deref().is_some_and(|notice| {
                notice.contains("强制禁用") && notice.contains("1")
            }));
        }
        window.click("terminal-trigger-export", app);
        window.render_frame(app);
        let exported = view
            .read(app)
            .terminal_triggers
            .dialog
            .as_ref()
            .expect("dialog")
            .json_input
            .read(app)
            .value()
            .to_string();
        assert!(exported.contains("\"version\": 1"));
        assert!(exported.contains("safe-import"));
        assert!(!exported.contains("ui.terminalTriggersEnc"));
        window.click("terminal-trigger-save", app);
        window.render_frame(app);
        assert!(
            !view
                .read(app)
                .terminal_triggers
                .rules
                .iter()
                .find(|rule| rule.id == "danger-import")
                .expect("imported rule")
                .enabled
        );
    });
}

#[gpui_kit::test]
fn terminal_trigger_notify_title_highlight_history_and_reset(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    let rule = terminal_trigger_test_rule(
        "events",
        r"(ALERT|WARN): (\w+)",
        vec![
            OutputTriggerAction::Notify {
                title: "$1".to_owned(),
                body: "$2".to_owned(),
            },
            OutputTriggerAction::Highlight {
                range: orbit_terminal::OutputTriggerRange::Match,
                color: "yellow".to_owned(),
                label: Some("告警".to_owned()),
            },
            OutputTriggerAction::SetTitle {
                title: "事件-$2".to_owned(),
            },
        ],
    );
    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            let focus = cx.focus_handle();
            shell.terminal_tabs.push(terminal_trigger_test_tab(
                1,
                "node-a",
                "原始标签",
                TerminalKind::Ssh,
                focus,
            ));
            shell.active_terminal = Some(1);
            shell.model.select_section(AppSection::Terminal);
            shell
                .terminal_triggers
                .apply_rules(vec![rule.clone()])
                .expect("rules");
            for index in 0..40 {
                shell.feed_terminal_trigger_output(
                    "node-a",
                    Some("web-01"),
                    Some("prod"),
                    &format!("ALERT: item{index}\n"),
                    10_000,
                );
            }
            cx.notify();
        });
        window.render_frame(app);
        {
            let shell = view.read(app);
            let workbench = &shell.terminal_triggers;
            assert_eq!(
                workbench.notifications.len(),
                1,
                "Notify must be rate limited"
            );
            assert_eq!(
                workbench.history.len(),
                32,
                "per-session history must be capped"
            );
            assert_eq!(
                workbench.transient_titles.get("node-a").map(String::as_str),
                Some("事件-item39")
            );
            let highlight = workbench.latest_highlight.as_ref().expect("highlight");
            assert_eq!(highlight.label.as_deref(), Some("告警"));
            assert!(highlight.line.contains("item39"));
            assert!(window.try_find("terminal-trigger-notice").is_some());
            assert!(window.try_find("terminal-trigger-notice-dismiss").is_some());
            assert!(
                window
                    .try_find("terminal-trigger-highlight-banner")
                    .is_some()
            );
            assert!(window.try_find("terminal-trigger-title-reset").is_some());
        }

        window.click("terminal-trigger-title-reset", app);
        window.render_frame(app);
        assert!(
            !view
                .read(app)
                .terminal_triggers
                .transient_titles
                .contains_key("node-a")
        );
        window.click("terminal-triggers-open", app);
        window.render_frame(app);
        let retained_id = view
            .read(app)
            .terminal_triggers
            .history
            .front()
            .expect("retained history")
            .id;
        assert!(
            window
                .try_find(format!("terminal-trigger-event-{retained_id}"))
                .is_some()
        );
        assert!(window.try_find("terminal-trigger-notification-1").is_some());
        window.click("terminal-trigger-clear-events", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_triggers.history.is_empty());
        assert!(view.read(app).terminal_triggers.notifications.is_empty());
        assert!(view.read(app).terminal_triggers.latest_highlight.is_none());
    });
}

#[gpui_kit::test]
#[cfg(unix)]
fn terminal_trigger_send_text_targets_only_live_session_and_skips_command_logs(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let first_marker = temp.path().join("send-one.marker");
    let second_marker = temp.path().join("send-two.marker");
    let session =
        open_local_terminal_session(LocalShellSpec::new("/bin/sh"), 80, 24).expect("local session");
    let _ = session.send_input(b"echo __trigger_ready__\r".to_vec());
    let (view, cx) = cx.add_window_view(|window, cx| {
        let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path().join("data")))
            .expect("runtime");
        OrbitShell::from_runtime(runtime, window, cx)
    });
    let rules = vec![
        terminal_trigger_test_rule(
            "send-one",
            "SEND_ONE",
            vec![OutputTriggerAction::SendText {
                text: format!("touch '{}'\r", first_marker.display()),
            }],
        ),
        terminal_trigger_test_rule(
            "send-two",
            "SEND_TWO",
            vec![OutputTriggerAction::SendText {
                text: format!("touch '{}'\r", second_marker.display()),
            }],
        ),
    ];
    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            let focus = cx.focus_handle();
            let mut tab =
                terminal_trigger_test_tab(9, "local-9", "本地 · sh", TerminalKind::Local, focus);
            tab.local_session = Some(session);
            shell.terminal_tabs.push(tab);
            shell.active_terminal = Some(9);
            shell
                .terminal_triggers
                .apply_rules(rules)
                .expect("apply rules");
            cx.notify();
        });
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let ready = cx.update(|window, app| {
            window.render_frame(app);
            view.read(app)
                .terminal_tabs
                .first()
                .and_then(|tab| tab.local_session.as_ref())
                .is_some_and(|session| {
                    String::from_utf8_lossy(&session.output_snapshot())
                        .contains("__trigger_ready__")
                })
        });
        if ready {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "local shell did not become ready"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    cx.update(|_, app| {
        view.update(app, |shell, cx| {
            assert!(shell.feed_terminal_trigger_output("local-9", None, None, "SEND_ONE\n", 1,));
            cx.notify();
        });
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !first_marker.exists() {
        cx.run_until_parked();
        assert!(
            std::time::Instant::now() < deadline,
            "SendText did not reach live session"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    cx.update(|_, app| {
        {
            let shell = view.read(app);
            let tab = &shell.terminal_tabs[0];
            assert!(tab.pending_commands.is_empty());
            assert!(
                shell
                    .terminal_triggers
                    .history
                    .back()
                    .is_some_and(|record| {
                        record.summary.contains("已向会话发送")
                            && !record.detail.contains("touch")
                            && !record.summary.contains("touch")
                    })
            );
            assert!(!shell.model.activity.contains("touch"));
        }
        view.update(app, |shell, _| {
            shell.terminal_tabs[0]
                .local_session
                .as_ref()
                .expect("session")
                .close();
        });
    });

    // The tab's local session was closed, so a second match must drop silently.
    cx.update(|_, app| {
        view.update(app, |shell, _| {
            shell.feed_terminal_trigger_output("local-9", None, None, "SEND_TWO\n", 2);
        });
    });
    std::thread::sleep(Duration::from_millis(120));
    assert!(!second_marker.exists());
    cx.update(|_, app| {
        assert!(
            view.read(app)
                .terminal_triggers
                .history
                .back()
                .is_some_and(|record| record.summary.contains("已丢弃"))
        );
    });
}

#[gpui_kit::test]
fn terminal_trigger_local_command_requires_confirmation_and_cancel_never_executes(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let marker = temp.path().join("confirmed-command.marker");
    let runtime =
        NativeRuntime::open(RuntimePaths::for_data_dir(temp.path().join("data"))).expect("runtime");
    let handle = runtime.clone();
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));
    let command = format!("MY_TOKEN=super-secret-marker touch '{}'", marker.display());
    cx.update(|window, app| {
        view.update(app, |shell, _| {
            shell
                .terminal_triggers
                .apply_rules(vec![terminal_trigger_test_rule(
                    "local",
                    "RUN_LOCAL",
                    vec![OutputTriggerAction::RunLocalCommand {
                        command: command.clone(),
                    }],
                )])
                .expect("rules");
            shell.feed_terminal_trigger_output("session-a", Some("host"), None, "RUN_LOCAL\n", 1);
        });
        window.render_frame(app);
        assert!(
            !marker.exists(),
            "matching a local-command trigger must never silently execute"
        );
        assert!(window.try_find("terminal-trigger-command-dialog").is_some());
        assert!(
            window
                .try_find("terminal-trigger-command-preview")
                .is_some()
        );
        {
            let request = view
                .read(app)
                .terminal_triggers
                .pending_command()
                .expect("pending command");
            assert!(!request.redacted_command.contains("super-secret-marker"));
            assert!(request.redacted_command.contains("[REDACTED]"));
        }
        window.click("terminal-trigger-command-cancel", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_triggers.pending_command().is_none());
        assert!(!marker.exists(), "cancel must not execute the command");
        assert!(
            view.read(app)
                .terminal_triggers
                .history
                .back()
                .is_some_and(|record| record.summary.contains("已取消"))
        );

        view.update(app, |shell, _| {
            shell.feed_terminal_trigger_output("session-a", Some("host"), None, "RUN_LOCAL\n", 2);
        });
        window.render_frame(app);
        window.click("terminal-trigger-command-confirm", app);
        window.render_frame(app);
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        cx.executor().advance_clock(Duration::from_millis(25));
        cx.run_until_parked();
        let done = cx.update(|_, app| {
            view.read(app).terminal_triggers.active_commands.is_empty()
                && view.read(app).terminal_triggers.pending_commands.is_empty()
        });
        if done && marker.exists() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "confirmed local command did not complete"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        marker.exists(),
        "confirmed local command should execute once"
    );
    assert!(
        handle
            .load_terminal_triggers_blocking()
            .expect("load rules")
            .is_empty(),
        "running a direct test rule must not write trigger settings"
    );
    cx.update(|_, app| {
        assert!(
            view.read(app)
                .terminal_triggers
                .history
                .iter()
                .any(|record| record.summary.contains("本地命令完成"))
        );
    });
}

#[gpui_kit::test]
fn terminal_trigger_preview_confirm_does_not_execute_local_command(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let marker = temp.path().join("preview-never.marker");
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    cx.update(|window, app| {
        view.update(app, |shell, _| {
            shell
                .terminal_triggers
                .apply_rules(vec![terminal_trigger_test_rule(
                    "preview-local",
                    "RUN_PREVIEW",
                    vec![OutputTriggerAction::RunLocalCommand {
                        command: format!("touch '{}'", marker.display()),
                    }],
                )])
                .expect("apply");
            shell.feed_terminal_trigger_output("preview", None, None, "RUN_PREVIEW\n", 1);
        });
        window.render_frame(app);
        assert!(window.try_find("terminal-trigger-command-dialog").is_some());
        window.click("terminal-trigger-command-confirm", app);
        window.render_frame(app);
        assert!(!marker.exists());
        assert!(view.read(app).terminal_triggers.pending_command().is_none());
        assert!(view.read(app).model.activity.contains("预览模式"));
        assert!(
            view.read(app)
                .terminal_triggers
                .history
                .back()
                .is_some_and(|record| record.summary.contains("未执行"))
        );
    });
}

#[gpui_kit::test]
fn terminal_trigger_runtime_dialog_save_is_encrypted_and_reloads(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
    let handle = runtime.clone();
    let (view, cx) = cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));
    cx.update(|window, app| {
        window.render_frame(app);
        window.click("nav-terminal", app);
        window.render_frame(app);
        window.click("terminal-triggers-open", app);
        window.render_frame(app);
        window.click("terminal-trigger-new", app);
        window.render_frame(app);
        view.update(app, |shell, cx| {
            let dialog = shell.terminal_triggers.dialog.as_ref().expect("dialog");
            dialog.name_input.update(cx, |state, cx| {
                state.set_value("Runtime Encrypted Rule", window, cx);
            });
            dialog.pattern_input.update(cx, |state, cx| {
                state.set_value("SECRET_PATTERN_[0-9]+", window, cx);
            });
            dialog.notify_title_input.update(cx, |state, cx| {
                state.set_value("Runtime Notice", window, cx);
            });
            dialog.notify_body_input.update(cx, |state, cx| {
                state.set_value("$0", window, cx);
            });
        });
        window.click("terminal-trigger-save", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_triggers.dialog.is_none());
        let rules = handle
            .load_terminal_triggers_blocking()
            .expect("load runtime triggers");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].pattern, "SECRET_PATTERN_[0-9]+");
        let stored = handle
            .settings_blocking()
            .expect("settings")
            .extra
            .get("ui.terminalTriggersEnc")
            .and_then(serde_json::Value::as_str)
            .expect("encrypted setting")
            .to_owned();
        assert!(!stored.contains("SECRET_PATTERN"));
        assert!(!stored.contains("Runtime Notice"));
        assert!(!stored.contains("Runtime Encrypted Rule"));
    });
}

#[gpui_kit::test]
fn terminal_trigger_command_executor_bounds_output_timeout_and_cancel(cx: &mut TestAppContext) {
    let _ = cx;
    let redacted = super::terminal::redact_trigger_command(
        "curl --password=alpha-secret -H 'Authorization: Bearer beta-secret' API_TOKEN=gamma-secret https://example.test",
    );
    assert!(!redacted.contains("alpha-secret"));
    assert!(!redacted.contains("beta-secret"));
    assert!(!redacted.contains("gamma-secret"));
    assert!(redacted.contains("[REDACTED]"));

    let encoded = super::terminal::encode_trigger_send_text("ok\u{0}\u{1b}[31m\r\nnext\n");
    assert_eq!(encoded, b"ok[31m\rnext\r");
    #[cfg(unix)]
    {
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let timeout = super::terminal::execute_trigger_command(
            "printf 123456789; sleep 1",
            Duration::from_millis(120),
            &cancel,
            5,
        );
        assert_eq!(
            timeout.outcome,
            super::terminal::TerminalTriggerCommandOutcome::TimedOut
        );
        assert_eq!(timeout.output_bytes, 5);
        assert!(timeout.output_truncated);
    }
    #[cfg(unix)]
    {
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel_thread = Arc::clone(&cancel);
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            cancel_thread.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let started = std::time::Instant::now();
        let result = super::terminal::execute_trigger_command(
            "sleep 5",
            Duration::from_secs(4),
            &cancel,
            1024,
        );
        canceller.join().expect("canceller");
        assert_eq!(
            result.outcome,
            super::terminal::TerminalTriggerCommandOutcome::Cancelled
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}

#[gpui_kit::test]
fn terminal_trigger_delayed_scope_poll_and_session_close_cleanup(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    let mut rule = terminal_trigger_test_rule(
        "delayed",
        "DONE",
        vec![OutputTriggerAction::SetTitle {
            title: "延迟完成".to_owned(),
        }],
    );
    rule.delay_ms = 1_000;
    rule.scope = OutputTriggerScope {
        hosts: vec!["web-*".to_owned()],
        groups: vec!["prod".to_owned()],
    };
    cx.update(|_, app| {
        view.update(app, |shell, cx| {
            shell
                .terminal_triggers
                .apply_rules(vec![rule])
                .expect("rules");
            assert!(!shell.feed_terminal_trigger_output(
                "node-a",
                Some("db-01"),
                Some("prod"),
                "DONE\n",
                100,
            ));
            assert_eq!(shell.terminal_triggers.engine.pending_event_count(), 0);
            assert!(!shell.feed_terminal_trigger_output(
                "node-a",
                Some("web-01"),
                Some("prod"),
                "DONE\n",
                100,
            ));
            assert_eq!(shell.terminal_triggers.engine.pending_event_count(), 1);
            assert!(!shell.poll_terminal_triggers(1_099, cx));
            assert!(shell.terminal_triggers.transient_title("node-a").is_none());
            assert!(shell.poll_terminal_triggers(1_100, cx));
            assert_eq!(
                shell.terminal_triggers.transient_title("node-a"),
                Some("延迟完成")
            );
            assert!(!shell.feed_terminal_trigger_output(
                "node-a",
                Some("web-01"),
                Some("prod"),
                "DONE\n",
                2_000,
            ));
            assert_eq!(shell.terminal_triggers.engine.pending_event_count(), 1);
            shell.terminal_triggers.close_session("node-a");
            assert_eq!(shell.terminal_triggers.engine.pending_event_count(), 0);
            assert_eq!(shell.terminal_triggers.engine.session_count(), 0);
            assert!(shell.terminal_triggers.transient_title("node-a").is_none());
            cx.notify();
        });
    });
}

#[gpui_kit::test]
fn settings_download_cache_policy_validates_and_previews(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    cx.update(|window, app| {
        window.render_frame(app);
        window.click("open-settings", app);
        window.render_frame(app);

        let age = view
            .read(app)
            .download_policy
            .max_age_input
            .clone()
            .expect("age input");
        let mib = view
            .read(app)
            .download_policy
            .max_mib_input
            .clone()
            .expect("capacity input");
        assert_eq!(age.read(app).value(), "7");
        assert_eq!(mib.read(app).value(), "512");
        assert!(window.try_find("settings-download-age").is_some());
        assert!(window.try_find("settings-download-mib").is_some());
        assert!(window.try_find("settings-download-save").is_some());

        age.update(app, |state, cx| state.set_value("0", window, cx));
        window.render_frame(app);
        window.click("settings-download-save", app);
        window.render_frame(app);
        assert!(
            view.read(app)
                .download_policy
                .error
                .as_deref()
                .is_some_and(|error| error.contains("保留天数"))
        );
        assert!(window.try_find("settings-download-error").is_some());

        age.update(app, |state, cx| state.set_value("30", window, cx));
        mib.update(app, |state, cx| state.set_value("1024", window, cx));
        window.render_frame(app);
        window.click("settings-download-save", app);
        window.render_frame(app);
        let shell = view.read(app);
        assert!(shell.download_policy.error.is_none());
        assert!(
            shell
                .download_policy
                .notice
                .as_deref()
                .is_some_and(|notice| notice.contains("预览模式") && notice.contains("1024 MiB"))
        );
        assert!(window.try_find("settings-download-notice").is_some());
    });
}

#[gpui_kit::test]
fn terminal_context_menu_selects_copies_searches_and_isolates_ids(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
    cx.update(|window, app| {
        view.update(app, |shell, cx| {
            let focus = cx.focus_handle();
            let tab = terminal_trigger_test_tab(
                61,
                "context-node",
                "context-node",
                TerminalKind::Ssh,
                focus,
            );
            shell.terminal_tabs.push(tab);
            shell.active_terminal = Some(61);
            shell.terminal_layout.context_menu = Some(TerminalContextMenu {
                tab_id: 61,
                x: 12.,
                y: 18.,
            });
            shell.model.select_section(AppSection::Terminal);
            cx.notify();
        });
        window.render_frame(app);
        assert!(window.try_find("terminal-context-menu").is_some());
        assert!(window.try_find("terminal-context-copy-selection").is_some());
        assert!(window.try_find("terminal-context-copy-screen").is_some());
        assert!(window.try_find("terminal-context-select-all").is_some());
        assert!(window.try_find("terminal-context-search").is_some());

        window.click("terminal-context-select-all", app);
        window.render_frame(app);
        {
            let shell = view.read(app);
            assert!(shell.terminal_layout.context_menu.is_none());
            let selection = shell.terminal_tabs[0].selection.expect("selection");
            let size = shell.terminal_tabs[0].snapshot.size;
            assert_eq!(selection.anchor, (0, 0));
            assert_eq!(
                selection.focus,
                (usize::from(size.rows) - 1, usize::from(size.cols) - 1)
            );
        }

        view.update(app, |shell, cx| {
            shell.terminal_layout.context_menu = Some(TerminalContextMenu {
                tab_id: 61,
                x: 12.,
                y: 18.,
            });
            cx.notify();
        });
        window.render_frame(app);
        window.click("terminal-context-copy-selection", app);
        window.render_frame(app);
        assert!(
            app.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref()
                .is_some_and(|text| text.contains("trigger test terminal"))
        );

        view.update(app, |shell, cx| {
            shell.terminal_layout.context_menu = Some(TerminalContextMenu {
                tab_id: 61,
                x: 12.,
                y: 18.,
            });
            cx.notify();
        });
        window.render_frame(app);
        window.click("terminal-context-search", app);
        window.render_frame(app);
        assert!(view.read(app).terminal_tabs[0].search.is_some());
        assert!(view.read(app).terminal_layout.context_menu.is_none());
    });
}

//! 会话日志：按终端标签展示捕获的会话输出，可切换、复制与清空。

use super::*;

impl OrbitShell {
    pub(super) fn logs_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.model.selected().cloned();
        let preview = self.terminal_tabs.is_empty() && !self.is_runtime_open();
        let mut selected_tab = None;
        if let Some(id) = self.log_tab {
            selected_tab = self.terminal_tabs.iter().find(|tab| tab.id == id);
        }
        if selected_tab.is_none()
            && let Some(id) = self.active_terminal
        {
            selected_tab = self.terminal_tabs.iter().find(|tab| tab.id == id);
        }
        if selected_tab.is_none() {
            selected_tab = self.terminal_tabs.first();
        }
        let demo_text = if preview {
            snapshot_plain_text(&self.terminal_preview)
        } else {
            String::new()
        };

        let mut list = v_flex()
            .id("session-log-tabs")
            .w(px(248.))
            .h_full()
            .flex_shrink_0()
            .overflow_y_scroll()
            .px(px(10.))
            .pt(px(10.))
            .pb(px(12.))
            .gap(px(4.))
            .border_r_1()
            .border_color(theme::hairline_soft());
        for tab in &self.terminal_tabs {
            let active = selected_tab.is_some_and(|selected| selected.id == tab.id);
            let status = match &tab.status {
                TerminalStatus::Connecting => theme::warning(),
                TerminalStatus::Connected => theme::success(),
                TerminalStatus::Closed => theme::text_faint(),
                TerminalStatus::Failed(_) => theme::danger(),
            };
            let tab_id = tab.id;
            let size_label = if tab.output_log.is_empty() {
                "暂无输出".to_owned()
            } else {
                format!("{} 字符", tab.output_log_chars)
            };
            list = list.child(
                v_flex()
                    .id(format!("session-log-tab-{tab_id}"))
                    .w_full()
                    .flex_shrink_0()
                    .px(px(10.))
                    .py(px(8.))
                    .gap(px(3.))
                    .rounded(px(8.))
                    .when(active, |this| this.bg(theme::surface_hover()))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::surface_raised()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.log_tab = Some(tab_id);
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(7.))
                            .child(div().size(px(6.)).rounded(px(999.)).bg(status))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.5))
                                    .font_medium()
                                    .text_color(if active {
                                        theme::text_strong()
                                    } else {
                                        theme::text_body()
                                    })
                                    .child(tab.node_name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family("monospace")
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child(tab.endpoint.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child(size_label),
                    )
                    .test_support(),
            );
        }
        if preview {
            list = list.child(
                v_flex()
                    .id("session-log-demo-tab")
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .gap(px(3.))
                    .rounded(px(8.))
                    .bg(theme::surface_hover())
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(7.))
                            .child(div().size(px(6.)).rounded(px(999.)).bg(theme::success()))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_medium()
                                    .text_color(theme::text_strong())
                                    .child("edge-gateway-01"),
                            ),
                    )
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child("ops@10.0.12.8:22"),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child("预览"),
                    )
                    .test_support(),
            );
        }

        let (tab_title, tab_endpoint, log_text, truncated, has_tab, tab_id) =
            if let Some(tab) = selected_tab {
                (
                    tab.node_name.clone(),
                    tab.endpoint.clone(),
                    tab.output_log.clone(),
                    tab.output_log_truncated,
                    true,
                    Some(tab.id),
                )
            } else if preview {
                (
                    "edge-gateway-01 · 预览".to_owned(),
                    "ops@10.0.12.8:22".to_owned(),
                    demo_text,
                    false,
                    false,
                    None,
                )
            } else {
                (
                    String::new(),
                    String::new(),
                    String::new(),
                    false,
                    false,
                    None,
                )
            };
        let has_content = has_tab || preview;
        let can_copy_log = !log_text.trim().is_empty();
        let filter = self
            .log_filter_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();

        let log_body: AnyElement = if has_content {
            let mut display = String::new();
            if truncated && filter.is_empty() {
                display.push_str("… 较早输出已略去，仅保留最近 200 KB …\n");
            }
            if log_text.trim().is_empty() {
                display.push_str("等待终端输出…\n");
            } else if filter.is_empty() {
                display.push_str(&log_text);
            } else {
                let matched = log_text
                    .lines()
                    .filter(|line| line.to_lowercase().contains(&filter))
                    .collect::<Vec<_>>();
                if matched.is_empty() {
                    display.push_str(&format!("没有匹配「{filter}」的日志行\n"));
                } else {
                    display.push_str(&matched.join("\n"));
                }
            }
            v_flex()
                .id("session-log-scroll")
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .overflow_y_scroll()
                .px(px(18.))
                .py(px(14.))
                .child(
                    div()
                        .font_family("monospace")
                        .text_size(px(12.))
                        .text_color(theme::text_body())
                        .child(display),
                )
                .test_support()
                .into_any_element()
        } else {
            v_flex()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(icon_tile(IconName::ScrollText, theme::text_faint(), 44.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_medium()
                        .text_color(theme::text_body())
                        .child("还没有会话日志"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme::text_faint())
                        .child("打开终端会话后，这里会保留最近 200 KB 的清理输出。"),
                )
                .child(
                    Button::new("logs-open-terminal")
                        .primary()
                        .h(px(32.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.enter_section(AppSection::Terminal, window, cx);
                        }))
                        .label("打开终端"),
                )
                .into_any_element()
        };

        let right = v_flex()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .h_full()
            .overflow_hidden()
            .when(has_content, |this| {
                this.child(
                    h_flex()
                        .w_full()
                        .h(px(40.))
                        .flex_shrink_0()
                        .px(px(16.))
                        .gap(px(8.))
                        .items_center()
                        .border_b_1()
                        .border_color(theme::hairline_soft())
                        .child(theme::icon(
                            IconName::SquareTerminal,
                            14.,
                            theme::text_muted(),
                        ))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_semibold()
                                .text_color(theme::text_body())
                                .child(tab_title),
                        )
                        .child(
                            div()
                                .font_family("monospace")
                                .text_size(px(11.))
                                .text_color(theme::text_faint())
                                .child(tab_endpoint),
                        )
                        .when_some(self.log_filter_input.as_ref(), |this, input| {
                            this.child(
                                div()
                                    .w(px(160.))
                                    .child(Input::new(input).id("session-log-filter").w_full()),
                            )
                        })
                        .child(div().flex_1())
                        .when_some(self.log_status.clone(), |this, status| {
                            this.child(
                                div()
                                    .max_w(px(260.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(11.))
                                    .text_color(if status.starts_with("已导出") {
                                        theme::success()
                                    } else {
                                        theme::danger()
                                    })
                                    .child(status),
                            )
                        })
                        .when_some(tab_id, |this, tab_id| {
                            if self.log_clear_confirm == Some(tab_id) {
                                return this.child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .child(
                                            Button::new("session-log-clear-confirm")
                                                .secondary()
                                                .h(px(28.))
                                                .px(px(9.))
                                                .rounded(px(6.))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(tab) = this
                                                        .terminal_tabs
                                                        .iter_mut()
                                                        .find(|tab| tab.id == tab_id)
                                                    {
                                                        tab.output_log.clear();
                                                        tab.output_log_chars = 0;
                                                        tab.output_log_truncated = false;
                                                        this.model.activity = format!(
                                                            "已清空 {} 的会话日志",
                                                            tab.node_name
                                                        );
                                                    }
                                                    this.log_clear_confirm = None;
                                                    cx.notify();
                                                }))
                                                .label("确认清空"),
                                        )
                                        .child(
                                            Button::new("session-log-clear-cancel")
                                                .ghost()
                                                .h(px(28.))
                                                .px(px(8.))
                                                .rounded(px(6.))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.log_clear_confirm = None;
                                                    cx.notify();
                                                }))
                                                .label("取消"),
                                        ),
                                );
                            }
                            this.child(
                                Button::new("session-log-clear")
                                    .ghost()
                                    .size(px(28.))
                                    .rounded(px(6.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.log_clear_confirm = Some(tab_id);
                                        cx.notify();
                                    }))
                                    .child(theme::icon(IconName::Eraser, 13., theme::text_muted())),
                            )
                        })
                        .child(
                            Button::new("session-log-copy")
                                .secondary()
                                .h(px(28.))
                                .px(px(9.))
                                .rounded(px(6.))
                                .disabled(!can_copy_log)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let text = match tab_id {
                                        Some(id) => this
                                            .terminal_tabs
                                            .iter()
                                            .find(|tab| tab.id == id)
                                            .map(|tab| tab.output_log.clone())
                                            .unwrap_or_default(),
                                        None => snapshot_plain_text(&this.terminal_preview),
                                    };
                                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                                    this.model.activity =
                                        format!("已复制会话日志（{} 字符）", text.chars().count());
                                    cx.notify();
                                }))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .child(theme::icon(IconName::Copy, 12., theme::text_body()))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(theme::text_body())
                                                .child("复制日志"),
                                        ),
                                ),
                        )
                        .child(
                            Button::new("session-log-export")
                                .secondary()
                                .h(px(28.))
                                .px(px(9.))
                                .rounded(px(6.))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.export_session_log(window, cx);
                                }))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .child(theme::icon(
                                            IconName::Download,
                                            12.,
                                            theme::text_body(),
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(theme::text_body())
                                                .child("导出"),
                                        ),
                                ),
                        ),
                )
            })
            .child(log_body);

        h_flex()
            .relative()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .h_full()
            .overflow_hidden()
            .bg(theme::canvas())
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .h_full()
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .w_full()
                            .h(px(48.))
                            .flex_shrink_0()
                            .px(px(24.))
                            .items_center()
                            .gap(px(10.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(theme::icon(IconName::ScrollText, 16., theme::text_muted()))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child("会话日志"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(theme::text_faint())
                                    .child(if self.terminal_tabs.is_empty() && preview {
                                        "演示会话".to_owned()
                                    } else {
                                        format!("{} 个会话", self.terminal_tabs.len())
                                    }),
                            )
                            .child(div().flex_1())
                            .when(preview, |this| {
                                this.child(
                                    div()
                                        .px(px(7.))
                                        .py(px(2.))
                                        .rounded(px(6.))
                                        .bg(theme::surface())
                                        .text_size(px(10.5))
                                        .text_color(theme::text_muted())
                                        .child("预览"),
                                )
                            })
                            .when_some(selected.clone(), |this, node| {
                                this.child(node_context_chip(&node))
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h(px(0.))
                            .w_full()
                            .overflow_hidden()
                            .child(list)
                            .child(right),
                    ),
            )
            .child(self.session_rail(cx))
            .into_any_element()
    }

    pub(super) fn export_session_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut selected_tab = None;
        if let Some(id) = self.log_tab {
            selected_tab = self.terminal_tabs.iter().find(|tab| tab.id == id);
        }
        if selected_tab.is_none()
            && let Some(id) = self.active_terminal
        {
            selected_tab = self.terminal_tabs.iter().find(|tab| tab.id == id);
        }
        if selected_tab.is_none() {
            selected_tab = self.terminal_tabs.first();
        }
        let (text, file_stem) = if let Some(tab) = selected_tab {
            (
                tab.output_log.clone(),
                sanitize_log_file_stem(&tab.node_name),
            )
        } else if self.terminal_tabs.is_empty() && !self.is_runtime_open() {
            (
                snapshot_plain_text(&self.terminal_preview),
                "edge-gateway-01-preview".to_owned(),
            )
        } else {
            self.model.activity = "没有可导出的会话日志".to_owned();
            cx.notify();
            return;
        };
        let directory = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let suggested = format!("orbitdesk-{file_stem}-session.log");
        let receiver = cx.prompt_for_new_path(&directory, Some(suggested.as_str()));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let result = std::fs::write(&path, text.as_bytes());
            let _ = cx.update(|_window, app| {
                let _ = this.update(app, |shell, cx| {
                    let status = match result {
                        Ok(()) => format!("已导出到 {}", path.display()),
                        Err(error) => format!("导出失败：{error}"),
                    };
                    shell.model.activity = status.clone();
                    shell.log_status = Some(status);
                    cx.notify();
                });
            });
        })
        .detach();
    }
}

pub(super) fn sanitize_log_file_stem(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "session".to_owned()
    } else {
        trimmed.to_owned()
    }
}

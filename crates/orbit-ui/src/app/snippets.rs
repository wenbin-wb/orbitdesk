//! 快捷指令：保存常用命令片段，一键复制或发送到当前 SSH 终端。

use super::*;
use serde_json::{Value, json};

const SNIPPETS_SETTING_KEY: &str = "ui.snippets";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct SnippetEntry {
    pub id: u64,
    pub name: String,
    pub command: String,
    pub group: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SnippetVariable {
    pub name: String,
    pub default: String,
}

pub(super) struct SnippetVariableDialog {
    pub(super) command: String,
    pub(super) execute: bool,
    pub(super) inputs: Vec<SnippetVariableInput>,
    pub(super) danger_armed: bool,
    pub(super) error: Option<String>,
}

pub(super) struct SnippetVariableInput {
    pub(super) name: String,
    pub(super) input: Entity<InputState>,
}

pub(super) fn demo_snippets() -> Vec<SnippetEntry> {
    vec![
        SnippetEntry {
            id: 1,
            name: "磁盘占用".to_owned(),
            command: "df -h".to_owned(),
            group: "系统".to_owned(),
        },
        SnippetEntry {
            id: 2,
            name: "失败的服务".to_owned(),
            command: "systemctl --failed".to_owned(),
            group: "系统".to_owned(),
        },
        SnippetEntry {
            id: 3,
            name: "容器状态".to_owned(),
            command: "docker ps --format 'table {{.Names}}\\t{{.Status}}'".to_owned(),
            group: "容器".to_owned(),
        },
    ]
}

pub(super) fn load_snippets(runtime: &NativeRuntime) -> Vec<SnippetEntry> {
    runtime
        .settings_blocking()
        .ok()
        .and_then(|settings| settings.extra.get(SNIPPETS_SETTING_KEY).cloned())
        .and_then(|value| value.as_array().cloned())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let command = item.get("command")?.as_str()?.trim().to_owned();
                    if command.is_empty() {
                        return None;
                    }
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .unwrap_or("未命名指令")
                        .to_owned();
                    let group = item
                        .get("group")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_owned();
                    let id = item.get("id").and_then(Value::as_u64).unwrap_or(0);
                    Some(SnippetEntry {
                        id,
                        name,
                        command,
                        group,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn save_snippets(runtime: &NativeRuntime, snippets: &[SnippetEntry]) -> bool {
    let value = json!(
        snippets
            .iter()
            .map(|snippet| json!({
                "id": snippet.id,
                "name": snippet.name,
                "command": snippet.command,
                "group": snippet.group,
            }))
            .collect::<Vec<_>>()
    );
    runtime
        .update_settings_blocking(move |settings| {
            if settings.extra.get(SNIPPETS_SETTING_KEY) != Some(&value) {
                settings
                    .extra
                    .insert(SNIPPETS_SETTING_KEY.to_owned(), value.clone());
            }
        })
        .is_ok()
}

pub(super) fn next_snippet_id(snippets: &[SnippetEntry]) -> u64 {
    snippets.iter().map(|snippet| snippet.id).max().unwrap_or(0) + 1
}

impl OrbitShell {
    pub(super) fn snippets_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.model.selected().cloned();
        let editing = self.snippet_editing.is_some();
        let query = self
            .snippet_search_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        let visible = self
            .snippets
            .iter()
            .filter(|snippet| snippet_matches_query(snippet, &query))
            .cloned()
            .collect::<Vec<_>>();

        let form = v_flex()
            .w_full()
            .flex_shrink_0()
            .p(px(12.))
            .gap(px(8.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface())
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(190.)).flex_shrink_0().when_some(
                        self.snippet_name_input.as_ref(),
                        |this, input| {
                            this.child(Input::new(input).id("snippet-name-input").w_full())
                        },
                    ))
                    .child(div().flex_1().min_w(px(0.)).when_some(
                        self.snippet_command_input.as_ref(),
                        |this, input| {
                            this.child(Input::new(input).id("snippet-command-input").w_full())
                        },
                    ))
                    .child(div().w(px(130.)).flex_shrink_0().when_some(
                        self.snippet_group_input.as_ref(),
                        |this, input| {
                            this.child(Input::new(input).id("snippet-group-input").w_full())
                        },
                    ))
                    .child(
                        Button::new("snippet-save")
                            .primary()
                            .h(px(32.))
                            .px(px(12.))
                            .rounded(px(8.))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_snippet(window, cx)),
                            )
                            .label(if editing {
                                "保存修改"
                            } else {
                                "添加快捷指令"
                            }),
                    )
                    .when(editing, |this| {
                        this.child(
                            Button::new("snippet-cancel")
                                .ghost()
                                .h(px(32.))
                                .px(px(10.))
                                .rounded(px(8.))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.cancel_snippet_edit(window, cx)
                                }))
                                .label("取消"),
                        )
                    }),
            )
            .when_some(self.snippet_error.clone(), |this, error| {
                this.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme::danger())
                        .child(error),
                )
            })
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme::text_faint())
                    .child("名称可选；「仅填充」只写入不回车，「发送到终端」会回车执行，高风险命令需二次确认。"),
            );

        let rows = visible
            .iter()
            .map(|snippet| {
                let run_command = snippet.command.clone();
                let confirm_command = snippet.command.clone();
                let fill_command = snippet.command.clone();
                let copy = snippet.command.clone();
                let edit = snippet.clone();
                let delete_id = snippet.id;
                let confirm_run_id = snippet.id;
                let cancel_run_id = snippet.id;
                let confirm_delete_id = snippet.id;
                let cancel_delete_id = snippet.id;
                let dangerous = is_dangerous_command(&snippet.command);
                let editing_this = self.snippet_editing == Some(snippet.id);
                let run_confirm = self.snippet_confirm_run == Some(snippet.id);
                let delete_confirm = self.snippet_confirm_delete == Some(snippet.id);

                v_flex()
                    .w_full()
                    .flex_shrink_0()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if run_confirm {
                        theme::warning().opacity(0.45)
                    } else if delete_confirm {
                        theme::danger().opacity(0.45)
                    } else if editing_this {
                        theme::text_faint()
                    } else {
                        theme::hairline_soft()
                    })
                    .bg(theme::surface())
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .w_full()
                            .px(px(14.))
                            .py(px(11.))
                            .gap(px(12.))
                            .items_center()
                            .child(
                                div()
                                    .size(px(34.))
                                    .flex_shrink_0()
                                    .rounded(px(9.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(theme::surface_raised())
                                    .border_1()
                                    .border_color(theme::hairline())
                                    .child(theme::icon(
                                        IconName::SquareTerminal,
                                        15.,
                                        theme::text_muted(),
                                    )),
                            )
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
                                                    .text_size(px(13.))
                                                    .font_medium()
                                                    .text_color(theme::text_strong())
                                                    .child(snippet.name.clone()),
                                            )
                                            .when(dangerous, |this| {
                                                this.child(
                                                    div()
                                                        .px(px(5.))
                                                        .py(px(1.))
                                                        .rounded(px(4.))
                                                        .bg(theme::warning().opacity(0.14))
                                                        .text_size(px(10.))
                                                        .text_color(theme::warning())
                                                        .child("高风险"),
                                                )
                                            }),
                                    )
                                    .when(!snippet.group.is_empty(), |this| {
                                        this.child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(theme::text_faint())
                                                .child(format!("分组 · {}", snippet.group)),
                                        )
                                    })
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .font_family("monospace")
                                            .text_size(px(12.))
                                            .text_color(theme::text_muted())
                                            .child(snippet.command.clone()),
                                    ),
                            )
                            .child(
                                Button::new(format!("snippet-fill-{}", snippet.id))
                                    .ghost()
                                    .h(px(30.))
                                    .px(px(9.))
                                    .rounded(px(8.))
                                    .tooltip("只写入终端，不回车")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.fill_snippet_command(fill_command.clone(), window, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(theme::text_body())
                                            .child("仅填充"),
                                    ),
                            )
                            .child(
                                Button::new(format!("snippet-run-{}", snippet.id))
                                    .primary()
                                    .h(px(30.))
                                    .px(px(10.))
                                    .rounded(px(8.))
                                    .tooltip("发送到 SSH 终端并回车执行")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if dangerous {
                                            this.snippet_confirm_run = Some(confirm_run_id);
                                            this.snippet_confirm_delete = None;
                                            cx.notify();
                                        } else {
                                            this.run_snippet_command(
                                                run_command.clone(),
                                                window,
                                                cx,
                                            );
                                        }
                                    }))
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(theme::icon(
                                                IconName::Play,
                                                12.,
                                                theme::primary_ink(),
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_medium()
                                                    .text_color(theme::primary_ink())
                                                    .child("发送到终端"),
                                            ),
                                    ),
                            )
                            .child(
                                Button::new(format!("snippet-copy-{}", snippet.id))
                                    .ghost()
                                    .size(px(30.))
                                    .rounded(px(8.))
                                    .tooltip("复制指令")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy.clone(),
                                        ));
                                        this.model.activity = format!("已复制快捷指令 {copy}");
                                        cx.notify();
                                    }))
                                    .child(theme::icon(IconName::Copy, 14., theme::text_muted())),
                            )
                            .child(
                                Button::new(format!("snippet-edit-{}", snippet.id))
                                    .ghost()
                                    .size(px(30.))
                                    .rounded(px(8.))
                                    .tooltip("编辑指令")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.begin_edit_snippet(edit.clone(), window, cx);
                                    }))
                                    .child(theme::icon(IconName::Pencil, 14., theme::text_muted())),
                            )
                            .child(
                                Button::new(format!("snippet-delete-{}", snippet.id))
                                    .ghost()
                                    .size(px(30.))
                                    .rounded(px(8.))
                                    .tooltip("删除指令")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.snippet_confirm_delete = Some(delete_id);
                                        this.snippet_confirm_run = None;
                                        cx.notify();
                                    }))
                                    .child(theme::icon(IconName::Trash, 14., theme::text_muted())),
                            ),
                    )
                    .when(run_confirm, |this| {
                        this.child(
                            h_flex()
                                .w_full()
                                .px(px(14.))
                                .py(px(9.))
                                .gap(px(10.))
                                .items_center()
                                .bg(theme::warning().opacity(0.08))
                                .border_t_1()
                                .border_color(theme::warning().opacity(0.22))
                                .child(theme::icon(IconName::CircleAlert, 13., theme::warning()))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(11.5))
                                        .text_color(theme::warning())
                                        .child(format!(
                                            "将直接执行高风险指令：{}",
                                            snippet.command
                                        )),
                                )
                                .child(
                                    Button::new(format!("snippet-run-confirm-{}", snippet.id))
                                        .secondary()
                                        .h(px(28.))
                                        .px(px(10.))
                                        .rounded(px(6.))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.snippet_confirm_run = None;
                                            this.run_snippet_command(
                                                confirm_command.clone(),
                                                window,
                                                cx,
                                            );
                                        }))
                                        .label("确认执行"),
                                )
                                .child(
                                    Button::new(format!("snippet-run-cancel-{}", snippet.id))
                                        .ghost()
                                        .h(px(28.))
                                        .px(px(9.))
                                        .rounded(px(6.))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.snippet_confirm_run == Some(cancel_run_id) {
                                                this.snippet_confirm_run = None;
                                            }
                                            cx.notify();
                                        }))
                                        .label("取消"),
                                ),
                        )
                    })
                    .when(delete_confirm, |this| {
                        this.child(
                            h_flex()
                                .w_full()
                                .px(px(14.))
                                .py(px(9.))
                                .gap(px(10.))
                                .items_center()
                                .bg(theme::danger().opacity(0.08))
                                .border_t_1()
                                .border_color(theme::danger().opacity(0.22))
                                .child(theme::icon(IconName::CircleAlert, 13., theme::danger()))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .text_size(px(11.5))
                                        .text_color(theme::danger())
                                        .child("确认删除这条快捷指令？此操作不可撤销。"),
                                )
                                .child(
                                    Button::new(format!("snippet-delete-confirm-{}", snippet.id))
                                        .secondary()
                                        .h(px(28.))
                                        .px(px(10.))
                                        .rounded(px(6.))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.snippet_confirm_delete = None;
                                            this.delete_snippet(confirm_delete_id, cx);
                                        }))
                                        .label("确认删除"),
                                )
                                .child(
                                    Button::new(format!("snippet-delete-cancel-{}", snippet.id))
                                        .ghost()
                                        .h(px(28.))
                                        .px(px(9.))
                                        .rounded(px(6.))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.snippet_confirm_delete == Some(cancel_delete_id)
                                            {
                                                this.snippet_confirm_delete = None;
                                            }
                                            cx.notify();
                                        }))
                                        .label("取消"),
                                ),
                        )
                    })
            })
            .collect::<Vec<_>>();

        let list = if self.snippets.is_empty() {
            v_flex()
                .w_full()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .py(px(48.))
                .child(icon_tile(IconName::Zap, theme::text_faint(), 44.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_medium()
                        .text_color(theme::text_body())
                        .child("还没有快捷指令"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme::text_faint())
                        .child("在上方填写名称和命令，保存后即可一键发送到终端。"),
                )
                .into_any_element()
        } else if visible.is_empty() {
            v_flex()
                .w_full()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .py(px(48.))
                .child(icon_tile(IconName::Search, theme::text_faint(), 44.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_medium()
                        .text_color(theme::text_body())
                        .child("没有匹配的快捷指令"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme::text_faint())
                        .child("换个关键词，或清空搜索框查看全部指令。"),
                )
                .into_any_element()
        } else {
            v_flex()
                .w_full()
                .gap(px(8.))
                .children(rows)
                .into_any_element()
        };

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
                            .child(theme::icon(IconName::Zap, 16., theme::text_muted()))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child("快捷指令"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(theme::text_faint())
                                    .child(if query.is_empty() {
                                        format!("{} 条", self.snippets.len())
                                    } else {
                                        format!("{}/{} 条", visible.len(), self.snippets.len())
                                    }),
                            )
                            .child(div().flex_1())
                            .when_some(self.snippet_search_input.as_ref(), |this, input| {
                                this.child(
                                    div().w(px(190.)).child(
                                        Input::new(input).id("snippet-search-input").w_full(),
                                    ),
                                )
                            })
                            .when_some(selected, |this, node| this.child(node_context_chip(&node))),
                    )
                    .child(
                        v_flex()
                            .id("snippets-scroll")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .px(px(24.))
                            .pt(px(16.))
                            .pb(px(16.))
                            .gap(px(12.))
                            .child(form)
                            .child(list)
                            .test_support(),
                    ),
            )
            .child(self.session_rail(cx))
            .into_any_element()
    }

    pub(super) fn save_snippet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .snippet_name_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        let command = self
            .snippet_command_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        let group = self
            .snippet_group_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        if command.is_empty() {
            self.snippet_error = Some("请填写要执行的命令。".to_owned());
            cx.notify();
            return;
        }
        let display_name = if name.is_empty() {
            command.chars().take(24).collect::<String>()
        } else {
            name
        };
        if let Some(editing) = self.snippet_editing {
            if let Some(entry) = self.snippets.iter_mut().find(|entry| entry.id == editing) {
                entry.name = display_name;
                entry.command = command;
                entry.group = group;
            }
            self.model.activity = "已更新快捷指令".to_owned();
        } else {
            let id = self.next_snippet_id;
            self.next_snippet_id += 1;
            self.snippets.push(SnippetEntry {
                id,
                name: display_name,
                command,
                group,
            });
            self.model.activity = "已添加快捷指令".to_owned();
        }
        self.snippet_editing = None;
        self.snippet_error = None;
        self.clear_snippet_inputs(window, cx);
        if !self.persist_snippets() {
            self.model.activity.push_str("（设置保存失败）");
        }
        cx.notify();
    }

    fn clear_snippet_inputs(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = &self.snippet_name_input {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
        if let Some(input) = &self.snippet_command_input {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
        if let Some(input) = &self.snippet_group_input {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
    }

    pub(super) fn begin_edit_snippet(
        &mut self,
        snippet: SnippetEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(input) = &self.snippet_name_input {
            input.update(cx, |state, cx| {
                state.set_value(snippet.name.clone(), window, cx)
            });
        }
        if let Some(input) = &self.snippet_command_input {
            input.update(cx, |state, cx| {
                state.set_value(snippet.command.clone(), window, cx)
            });
        }
        if let Some(input) = &self.snippet_group_input {
            input.update(cx, |state, cx| {
                state.set_value(snippet.group.clone(), window, cx)
            });
        }
        self.snippet_editing = Some(snippet.id);
        self.snippet_error = None;
        cx.notify();
    }

    pub(super) fn cancel_snippet_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.snippet_editing = None;
        self.snippet_error = None;
        self.clear_snippet_inputs(window, cx);
        cx.notify();
    }

    pub(super) fn delete_snippet(&mut self, id: u64, cx: &mut Context<Self>) {
        self.snippets.retain(|snippet| snippet.id != id);
        if self.snippet_editing == Some(id) {
            self.snippet_editing = None;
        }
        if self.snippet_confirm_delete == Some(id) {
            self.snippet_confirm_delete = None;
        }
        if self.snippet_confirm_run == Some(id) {
            self.snippet_confirm_run = None;
        }
        self.model.activity = "已删除快捷指令".to_owned();
        if !self.persist_snippets() {
            self.model.activity.push_str("（设置保存失败）");
        }
        cx.notify();
    }

    pub(super) fn persist_snippets(&self) -> bool {
        if let Some(runtime) = self.open_runtime() {
            save_snippets(&runtime, &self.snippets)
        } else {
            true
        }
    }

    pub(super) fn run_snippet_command(
        &mut self,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare_snippet_command(command, true, window, cx);
    }

    pub(super) fn fill_snippet_command(
        &mut self,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare_snippet_command(command, false, window, cx);
    }

    fn prepare_snippet_command(
        &mut self,
        command: String,
        execute: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let variables = parse_snippet_variables(&command);
        if variables.is_empty() {
            self.send_snippet_command(command, execute, window, cx);
            return;
        }
        let inputs = variables
            .into_iter()
            .map(|variable| {
                let placeholder = if variable.default.is_empty() {
                    format!("变量 {}", variable.name)
                } else {
                    format!("变量 {}，默认 {}", variable.name, variable.default)
                };
                let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
                if !variable.default.is_empty() {
                    input.update(cx, |state, cx| {
                        state.set_value(&variable.default, window, cx);
                    });
                }
                SnippetVariableInput {
                    name: variable.name,
                    input,
                }
            })
            .collect::<Vec<_>>();
        if let Some(first) = inputs.first() {
            first.input.update(cx, |state, cx| state.focus(window, cx));
        }
        let count = inputs.len();
        self.command_palette = None;
        self.intranet_dialog = None;
        self.backup_dialog = None;
        self.forward_dialog = None;
        self.node_editor = None;
        self.delete_confirm = None;
        self.snippet_confirm_run = None;
        self.snippet_confirm_delete = None;
        self.snippet_variable_dialog = Some(SnippetVariableDialog {
            command,
            execute,
            inputs,
            danger_armed: false,
            error: None,
        });
        self.model.activity = format!("请填写 {count} 个快捷指令变量");
        cx.notify();
    }

    pub(super) fn close_snippet_variable_dialog(&mut self, cx: &mut Context<Self>) {
        self.snippet_variable_dialog = None;
        self.model.activity = "已取消填写快捷指令变量".to_owned();
        cx.notify();
    }

    pub(super) fn submit_snippet_variable_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.snippet_variable_dialog.as_ref() else {
            return;
        };
        let values = dialog
            .inputs
            .iter()
            .map(|variable| {
                (
                    variable.name.clone(),
                    variable.input.read(cx).value().to_string(),
                )
            })
            .collect::<Vec<_>>();
        let command = expand_snippet_command(&dialog.command, &values);
        let execute = dialog.execute;
        if execute && is_dangerous_command(&command) && !dialog.danger_armed {
            if let Some(dialog) = self.snippet_variable_dialog.as_mut() {
                dialog.danger_armed = true;
                dialog.error =
                    Some("变量展开后的命令包含高风险操作，请确认后再次点击发送".to_owned());
            }
            cx.notify();
            return;
        }
        self.snippet_variable_dialog = None;
        self.send_snippet_command(command, execute, window, cx);
    }

    pub(super) fn snippet_variable_dialog_overlay(
        &self,
        dialog: &SnippetVariableDialog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("snippet-variable-dialog")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .w(px(500.))
                    .overflow_hidden()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(11.))
                            .px(px(18.))
                            .py(px(16.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(IconName::Zap, theme::accent(), 36.))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child("填写快捷指令变量"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child(if dialog.execute {
                                                "变量会替换后发送到当前 SSH 终端"
                                            } else {
                                                "变量会替换后仅填充到当前 SSH 终端"
                                            }),
                                    ),
                            )
                            .child(
                                Button::new("snippet-variable-close")
                                    .ghost()
                                    .h(px(28.))
                                    .px(px(8.))
                                    .rounded(px(7.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_snippet_variable_dialog(cx);
                                    }))
                                    .child(theme::icon(IconName::X, 14., theme::text_muted())),
                            ),
                    )
                    .child(
                        v_flex()
                            .p(px(18.))
                            .gap(px(10.))
                            .children(dialog.inputs.iter().map(|variable| {
                                v_flex()
                                    .w_full()
                                    .gap(px(5.))
                                    .child(
                                        div()
                                            .font_family("monospace")
                                            .text_size(px(11.))
                                            .text_color(theme::text_body())
                                            .child(format!("{{{{{}}}}}", variable.name)),
                                    )
                                    .child(
                                        div().w_full().child(
                                            Input::new(&variable.input)
                                                .id(format!("snippet-variable-{}", variable.name))
                                                .w_full(),
                                        ),
                                    )
                                    .into_any_element()
                            }))
                            .when_some(dialog.error.clone(), |this, error| {
                                this.child(
                                    div()
                                        .id("snippet-variable-error")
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
                            .justify_end()
                            .gap(px(8.))
                            .px(px(18.))
                            .py(px(14.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                Button::new("snippet-variable-cancel")
                                    .ghost()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_snippet_variable_dialog(cx);
                                    }))
                                    .label("取消"),
                            )
                            .child(
                                Button::new("snippet-variable-submit")
                                    .primary()
                                    .h(px(32.))
                                    .px(px(13.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_snippet_variable_dialog(window, cx);
                                    }))
                                    .label(if dialog.execute {
                                        "替换并发送"
                                    } else {
                                        "替换并填充"
                                    }),
                            ),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    fn send_snippet_command(
        &mut self,
        command: String,
        execute: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let payload = if execute {
            format!("{command}\r")
        } else {
            command.clone()
        };
        let action_label = if execute {
            "发送指令"
        } else {
            "填充指令"
        };
        let Some(node) = self.model.selected().cloned() else {
            self.model.activity = "请先选择一台在线主机".to_owned();
            cx.notify();
            return;
        };
        if !node.is_online() || !self.is_runtime_open() {
            cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
            self.model.activity = "预览模式或节点离线：已复制指令到剪贴板".to_owned();
            cx.notify();
            return;
        }
        let existing = self
            .terminal_tabs
            .iter()
            .find(|tab| tab.node_id == node.id)
            .map(|tab| tab.id);
        if let Some(tab_id) = existing
            && let Some(index) = self.terminal_tabs.iter().position(|tab| tab.id == tab_id)
        {
            let tab = &mut self.terminal_tabs[index];
            let name = tab.node_name.clone();
            let focus = tab.focus.clone();
            self.active_terminal = Some(tab_id);
            self.model.select_section(AppSection::Terminal);
            if let Some(session) = tab.session.as_ref() {
                tab.emulator.scroll_to_bottom();
                tab.snapshot = tab.emulator.snapshot();
                session.send_input(payload.clone().into_bytes());
                window.focus(&focus, cx);
                self.model.activity = format!("已向 {name} {action_label}：{command}");
            } else {
                tab.pending_commands.push(payload.clone());
                self.model.activity = format!("会话尚未就绪，指令已排队：{command}");
            }
            cx.notify();
            return;
        }
        self.model.select_section(AppSection::Terminal);
        self.open_terminal_for_selected(window, cx);
        if let Some(tab) = self
            .terminal_tabs
            .iter_mut()
            .find(|tab| tab.node_id == node.id)
        {
            if let Some(session) = tab.session.as_ref() {
                session.send_input(payload.clone().into_bytes());
                self.model.activity = format!("已向 {} {action_label}：{command}", tab.node_name);
            } else {
                tab.pending_commands.push(payload.clone());
                self.model.activity = format!("会话就绪后将执行指令：{command}");
            }
        }
        cx.notify();
    }
}

pub(super) fn parse_snippet_variables(command: &str) -> Vec<SnippetVariable> {
    let mut variables = Vec::new();
    let mut rest = command;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        if let Some(variable) = parse_snippet_variable(&after[..end])
            && !variables
                .iter()
                .any(|existing: &SnippetVariable| existing.name == variable.name)
        {
            variables.push(variable);
        }
        rest = &after[end + 2..];
    }
    variables
}

pub(super) fn expand_snippet_command(command: &str, values: &[(String, String)]) -> String {
    let mut expanded = String::with_capacity(command.len());
    let mut rest = command;
    while let Some(start) = rest.find("{{") {
        expanded.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            expanded.push_str(&rest[start..]);
            return expanded;
        };
        let token_len = 2 + end + 2;
        if let Some(variable) = parse_snippet_variable(&after[..end])
            && let Some((_, value)) = values.iter().find(|(name, _)| name == &variable.name)
        {
            expanded.push_str(value);
        } else {
            expanded.push_str(&rest[start..start + token_len]);
        }
        rest = &after[end + 2..];
    }
    expanded.push_str(rest);
    expanded
}

fn parse_snippet_variable(inner: &str) -> Option<SnippetVariable> {
    let inner = inner.trim();
    let (name, default) = match inner.split_once(':') {
        Some((name, default)) => (name.trim(), default.trim()),
        None => (inner, ""),
    };
    let mut characters = name.chars();
    let first = characters.next()?;
    if !(first.is_ascii_alphabetic() || first == '_')
        || !characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
        || name.len() > 64
        || default.len() > 4096
    {
        return None;
    }
    Some(SnippetVariable {
        name: name.to_owned(),
        default: default.to_owned(),
    })
}

pub(super) fn snippet_matches_query(snippet: &SnippetEntry, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    snippet.name.to_lowercase().contains(query)
        || snippet.command.to_lowercase().contains(query)
        || snippet.group.to_lowercase().contains(query)
}

pub(super) fn is_dangerous_command(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    const PATTERNS: [&str; 8] = [
        "rm -rf",
        "rm -fr",
        "rm -r -f",
        "dd if=",
        "mkfs",
        "chmod -r 777 /",
        "kill -9 1",
        "> /dev/",
    ];
    if PATTERNS.iter().any(|pattern| lower.contains(pattern)) {
        return true;
    }
    ["reboot", "shutdown", "poweroff", "halt"]
        .iter()
        .any(|word| {
            lower
                .split(|character: char| !character.is_ascii_alphanumeric())
                .any(|token| token == *word)
        })
}

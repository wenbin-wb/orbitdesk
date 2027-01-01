//! 设置对话框：集中管理界面、终端与监控偏好，并展示工作区信息。

use super::*;

impl OrbitShell {
    pub(super) fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = true;
        cx.notify();
    }

    pub(super) fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = false;
        cx.notify();
    }

    fn workspace_display_name(&self) -> &'static str {
        match &self.binding {
            RuntimeBinding::Demo => "预览工作区",
            RuntimeBinding::Open { .. } => "本地工作区",
            RuntimeBinding::Locked { .. } => "工作区已锁定",
            RuntimeBinding::Failed { .. } => "工作区异常",
        }
    }

    pub(super) fn settings_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let workspace_name = self.workspace_display_name();
        let workspace_hint = self.workspace_hint();
        let sidebar_label = if self.sidebar_collapsed {
            "已折叠"
        } else {
            "已展开"
        };
        let auto_label = if self.system_auto_refresh {
            "已开启"
        } else {
            "已关闭"
        };

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .id("settings-dialog")
                    .w(px(560.))
                    .max_h(px(720.))
                    .overflow_hidden()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .test_support()
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(10.))
                            .px(px(18.))
                            .py(px(14.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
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
                                        IconName::Settings,
                                        16.,
                                        theme::text_body(),
                                    )),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child("设置"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(theme::text_muted())
                                            .child("界面、终端与监控偏好会立即生效并自动保存"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("settings-close")
                                    .size(px(28.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(8.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, _, cx| this.close_settings(cx)))
                                    .child(theme::icon(IconName::X, 15., theme::text_muted()))
                                    .test_support(),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("settings-body")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .px(px(18.))
                            .py(px(14.))
                            .gap(px(10.))
                            .child(settings_section_caption("界面"))
                            .child(settings_row(
                                "侧边栏",
                                "折叠为 60px 图标栏，快捷键 ⌘B / Ctrl+Shift+B",
                                h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        Button::new("settings-sidebar")
                                            .secondary()
                                            .h(px(28.))
                                            .px(px(10.))
                                            .rounded(px(6.))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.sidebar_collapsed = !this.sidebar_collapsed;
                                                this.persist_sidebar_collapsed();
                                                cx.notify();
                                            }))
                                            .label(sidebar_label),
                                    )
                                    .into_any_element(),
                            ))
                            .child(settings_row(
                                "主机视图",
                                "列表适合批量浏览，网格以卡片展示",
                                h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        settings_toggle(
                                            "settings-host-view-list",
                                            IconName::List,
                                            "列表",
                                            self.host_view == HostViewMode::List,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.host_view = HostViewMode::List;
                                            cx.notify();
                                        }))
                                        .test_support(),
                                    )
                                    .child(
                                        settings_toggle(
                                            "settings-host-view-grid",
                                            IconName::LayoutGrid,
                                            "网格",
                                            self.host_view == HostViewMode::Grid,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.host_view = HostViewMode::Grid;
                                            cx.notify();
                                        }))
                                        .test_support(),
                                    )
                                    .into_any_element(),
                            ))
                            .child(settings_section_caption("终端与监控"))
                            .child(settings_row(
                                "终端字号",
                                "9–20px，渲染、选区与 PTY 行列同步更新",
                                h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        settings_icon_action("settings-font-dec", IconName::Minus)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.zoom_terminal_font(-1.0, window, cx);
                                            }))
                                            .test_support(),
                                    )
                                    .child(
                                        div()
                                            .w(px(46.))
                                            .text_center()
                                            .font_family("monospace")
                                            .text_size(px(12.))
                                            .text_color(theme::text_body())
                                            .child(format!("{:.0}px", self.terminal_font_size)),
                                    )
                                    .child(
                                        settings_icon_action("settings-font-inc", IconName::Plus)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.zoom_terminal_font(1.0, window, cx);
                                            }))
                                            .test_support(),
                                    )
                                    .into_any_element(),
                            ))
                            .child(settings_row(
                                "监控自动刷新",
                                "停留在系统页且已有盘点结果时每 5 秒重新采集",
                                Button::new("settings-auto-refresh")
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_system_auto_refresh(cx);
                                    }))
                                    .label(auto_label)
                                    .into_any_element(),
                            ))
                            .child(settings_section_caption("工作区"))
                            .child(
                                v_flex()
                                    .w_full()
                                    .flex_shrink_0()
                                    .gap(px(4.))
                                    .px(px(12.))
                                    .py(px(8.))
                                    .rounded(px(10.))
                                    .border_1()
                                    .border_color(theme::hairline_soft())
                                    .bg(theme::surface_raised().opacity(0.45))
                                    .child(settings_fact("工作区", workspace_name.to_owned()))
                                    .child(settings_fact("数据", workspace_hint))
                                    .child(settings_fact(
                                        "主机",
                                        format!(
                                            "{} 台 · {} 在线",
                                            self.model.nodes.len(),
                                            self.model.online_count()
                                        ),
                                    )),
                            ),
                    )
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
                                    .text_size(px(11.))
                                    .text_color(theme::text_faint())
                                    .child("偏好保存到本地工作区设置，不上传"),
                            )
                            .child(
                                Button::new("settings-done")
                                    .primary()
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| this.close_settings(cx)))
                                    .label("完成"),
                            ),
                    ),
            )
            .into_any_element()
    }
}

fn settings_section_caption(label: &'static str) -> AnyElement {
    div()
        .pt(px(2.))
        .text_size(px(11.))
        .font_medium()
        .text_color(theme::text_faint())
        .child(label)
        .into_any_element()
}

fn settings_row(label: &'static str, hint: &'static str, control: AnyElement) -> AnyElement {
    h_flex()
        .w_full()
        .flex_shrink_0()
        .items_center()
        .gap(px(12.))
        .px(px(12.))
        .py(px(9.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme::hairline_soft())
        .child(
            v_flex()
                .flex_1()
                .min_w(px(0.))
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_medium()
                        .text_color(theme::text_body())
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::text_faint())
                        .child(hint),
                ),
        )
        .child(control)
        .into_any_element()
}

fn settings_fact(label: &'static str, value: String) -> AnyElement {
    h_flex()
        .w_full()
        .h(px(24.))
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .flex_shrink_0()
                .w(px(56.))
                .text_size(px(11.5))
                .text_color(theme::text_muted())
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(11.5))
                .text_color(theme::text_body())
                .child(value),
        )
        .into_any_element()
}

fn settings_toggle(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    active: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(5.))
        .rounded(px(6.))
        .when(active, |this| this.bg(theme::surface_hover()))
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_raised()))
        .child(theme::icon(
            icon,
            13.,
            if active {
                theme::text_strong()
            } else {
                theme::text_muted()
            },
        ))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(if active {
                    theme::text_strong()
                } else {
                    theme::text_muted()
                })
                .child(label),
        )
}

fn settings_icon_action(id: &'static str, icon: IconName) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::hairline_soft())
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_raised()))
        .child(theme::icon(icon, 13., theme::text_body()))
}

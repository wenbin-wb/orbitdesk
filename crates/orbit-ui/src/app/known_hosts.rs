//! 已知主机：集中查看已固定指纹、探测新指纹并重置信任。

use super::*;

impl OrbitShell {
    pub(super) fn known_hosts_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.model.selected().cloned();
        let pinned = self
            .model
            .nodes
            .iter()
            .filter(|node| !node.host_key_fingerprint.trim().is_empty())
            .count();
        let total = self.model.nodes.len();

        let rows = self
            .model
            .nodes
            .iter()
            .map(|node| {
                let is_pinned = !node.host_key_fingerprint.trim().is_empty();
                let confirming = self.known_host_reset_confirm.as_deref() == Some(node.id.as_str());
                let status = status_color(node.status);
                let probe_id = node.id.clone();
                let reset_id = node.id.clone();
                let cancel_id = node.id.clone();
                let confirm_id = node.id.clone();
                let user = if node.user.trim().is_empty() {
                    "root"
                } else {
                    node.user.trim()
                };

                v_flex()
                    .w_full()
                    .flex_shrink_0()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if confirming {
                        theme::warning().opacity(0.45)
                    } else {
                        theme::hairline_soft()
                    })
                    .bg(theme::surface())
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .w_full()
                            .px(px(14.))
                            .py(px(10.))
                            .gap(px(12.))
                            .items_center()
                            .child(
                                div()
                                    .size(px(32.))
                                    .flex_shrink_0()
                                    .rounded(px(9.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(theme::surface_raised())
                                    .border_1()
                                    .border_color(theme::hairline())
                                    .child(theme::icon(
                                        if is_pinned {
                                            IconName::ShieldCheck
                                        } else {
                                            IconName::ShieldAlert
                                        },
                                        15.,
                                        if is_pinned {
                                            theme::success()
                                        } else {
                                            theme::warning()
                                        },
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
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .min_w(px(0.))
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .text_size(px(13.5))
                                                    .font_semibold()
                                                    .text_color(theme::text_strong())
                                                    .child(node.name.clone()),
                                            )
                                            .child(
                                                h_flex()
                                                    .items_center()
                                                    .gap(px(5.))
                                                    .child(
                                                        div()
                                                            .size(px(6.))
                                                            .rounded(px(999.))
                                                            .bg(status),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(11.5))
                                                            .text_color(theme::text_muted())
                                                            .child(node.status.label()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .px(px(6.))
                                                    .py(px(1.))
                                                    .rounded(px(5.))
                                                    .bg(theme::surface_raised())
                                                    .text_size(px(10.5))
                                                    .text_color(if is_pinned {
                                                        theme::text_muted()
                                                    } else {
                                                        theme::warning()
                                                    })
                                                    .child(if is_pinned {
                                                        "已固定"
                                                    } else {
                                                        "未固定"
                                                    }),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .font_family("monospace")
                                                    .text_size(px(11.))
                                                    .text_color(theme::text_faint())
                                                    .child(format!(
                                                        "{user}@{}:{}",
                                                        node.host, node.port
                                                    )),
                                            )
                                            .when(is_pinned, |this| {
                                                this.child(
                                                    div()
                                                        .text_size(px(11.))
                                                        .text_color(theme::text_faint())
                                                        .child(node.host_key_algorithm.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.))
                                                        .text_color(theme::text_faint())
                                                        .child(format!(
                                                            "确认于 {}",
                                                            format_time_ms(Some(
                                                                node.host_key_verified_at * 1000
                                                            ))
                                                        )),
                                                )
                                            }),
                                    ),
                            )
                            .when(is_pinned, |this| {
                                this.child(
                                    div()
                                        .max_w(px(320.))
                                        .min_w(px(120.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .font_family("monospace")
                                        .text_size(px(11.))
                                        .text_color(theme::text_muted())
                                        .child(node.host_key_fingerprint.clone()),
                                )
                            })
                            .child(
                                Button::new(format!("known-host-probe-{}", node.id))
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(9.))
                                    .rounded(px(6.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.probe_known_host(probe_id.clone(), cx);
                                    }))
                                    .label("探测"),
                            )
                            .child(
                                Button::new(format!("known-host-reset-{}", node.id))
                                    .ghost()
                                    .h(px(28.))
                                    .px(px(9.))
                                    .rounded(px(6.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.known_host_reset_confirm = Some(reset_id.clone());
                                        cx.notify();
                                    }))
                                    .label("重置"),
                            ),
                    )
                    .when(confirming, |this| {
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
                                .child(theme::icon(
                                    IconName::CircleAlert,
                                    13.,
                                    theme::warning(),
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .text_size(px(11.5))
                                        .text_color(theme::warning())
                                        .child("将清除该节点保存的主机指纹与 known_hosts 条目，下一次连接必须重新确认。"),
                                )
                                .child(
                                    Button::new(format!(
                                        "known-host-reset-confirm-{}",
                                        node.id
                                    ))
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm_reset_known_host(confirm_id.clone(), cx);
                                    }))
                                    .label("确认重置"),
                                )
                                .child(
                                    Button::new(format!(
                                        "known-host-reset-cancel-{}",
                                        node.id
                                    ))
                                    .ghost()
                                    .h(px(28.))
                                    .px(px(9.))
                                    .rounded(px(6.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.known_host_reset_confirm.as_deref()
                                            == Some(cancel_id.as_str())
                                        {
                                            this.known_host_reset_confirm = None;
                                        }
                                        cx.notify();
                                    }))
                                    .label("取消"),
                                ),
                        )
                    })
            })
            .collect::<Vec<_>>();

        let body: AnyElement = if self.model.nodes.is_empty() {
            v_flex()
                .w_full()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .py(px(64.))
                .child(icon_tile(IconName::BookLock, theme::text_faint(), 44.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_medium()
                        .text_color(theme::text_body())
                        .child("还没有主机"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme::text_faint())
                        .child("在主机页添加节点并探测指纹后，这里会列出信任记录。"),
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
                            .child(theme::icon(IconName::BookLock, 16., theme::text_muted()))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child("已知主机"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(theme::text_faint())
                                    .child(format!("{pinned}/{total} 台已固定指纹")),
                            )
                            .child(div().flex_1())
                            .when_some(selected, |this, node| this.child(node_context_chip(&node))),
                    )
                    .child(
                        v_flex()
                            .id("known-hosts-scroll")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .px(px(24.))
                            .pt(px(16.))
                            .pb(px(16.))
                            .gap(px(8.))
                            .child(body)
                            .test_support(),
                    ),
            )
            .child(self.session_rail(cx))
            .when_some(
                self.host_key_toast(self.model.selected(), cx),
                |this, toast| this.child(toast),
            )
            .into_any_element()
    }

    pub(super) fn probe_known_host(&mut self, node_id: String, cx: &mut Context<Self>) {
        let Some(index) = self.model.nodes.iter().position(|node| node.id == node_id) else {
            return;
        };
        if self.model.selected_node != Some(index) && !self.model.select_node(index) {
            return;
        }
        self.probe_selected_host_key(cx);
        cx.notify();
    }

    pub(super) fn confirm_reset_known_host(&mut self, node_id: String, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            self.known_host_reset_confirm = None;
            self.model.activity = "当前为预览工作区，无法重置主机密钥。".to_owned();
            cx.notify();
            return;
        };
        match runtime.reset_host_key_blocking(&node_id) {
            Ok(machine) => {
                self.pending_host_key = None;
                self.host_key_error = None;
                self.known_host_reset_confirm = None;
                self.refresh_model(cx);
                if let Some(index) = self.model.nodes.iter().position(|node| node.id == node_id) {
                    self.model.select_node(index);
                }
                self.model.activity = format!(
                    "已重置 {} 的主机密钥，请重新探测并确认指纹",
                    if machine.name.trim().is_empty() {
                        machine.host
                    } else {
                        machine.name
                    }
                );
            }
            Err(error) => {
                self.model.activity = format!("重置主机密钥失败 ({}): {error}", error.code());
            }
        }
        cx.notify();
    }
}

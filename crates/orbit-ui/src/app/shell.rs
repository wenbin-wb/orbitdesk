//! 应用壳层：侧栏、顶栏、状态栏、锁定/错误页与模块页。

use super::*;

impl OrbitShell {
    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .w(px(208.))
            .h_full()
            .flex_shrink_0()
            .bg(theme::sidebar())
            .border_r_1()
            .border_color(theme::hairline())
            .child(
                v_flex()
                    .px(px(14.))
                    .pt(px(14.))
                    .pb(px(10.))
                    .gap(px(12.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(9.))
                            .child(theme::brand_tile(26.))
                            .child(
                                v_flex()
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child("OrbitDesk"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(9.5))
                                            .text_color(theme::text_faint())
                                            .child("星轨工作台"),
                                    ),
                            ),
                    )
                    .child(
                        v_flex().gap(px(2.)).children(
                            AppSection::ALL
                                .into_iter()
                                .map(|section| self.nav_item(section, cx)),
                        ),
                    ),
            )
            .child(div().mx(px(12.)).h(px(1.)).bg(theme::hairline_soft()))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .pt(px(10.))
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .px(px(18.))
                            .pb(px(4.))
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .font_semibold()
                                    .text_color(theme::text_faint())
                                    .child("节点"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_faint())
                                    .child(format!("{} 在线", self.model.online_count())),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("sidebar-nodes")
                            .flex_1()
                            .min_h_0()
                            .px(px(8.))
                            .gap(px(1.))
                            .overflow_y_scroll()
                            .children(
                                self.model
                                    .nodes
                                    .iter()
                                    .enumerate()
                                    .map(|(index, node)| self.sidebar_node(index, node, cx)),
                            )
                            .when(self.model.nodes.is_empty(), |this| {
                                this.child(
                                    div()
                                        .px(px(12.))
                                        .py(px(10.))
                                        .text_size(px(10.5))
                                        .text_color(theme::text_faint())
                                        .child("尚无节点接入当前工作区"),
                                )
                            }),
                    ),
            )
            .child(self.sidebar_footer())
            .into_any_element()
    }

    pub(super) fn nav_item(&self, section: AppSection, cx: &mut Context<Self>) -> AnyElement {
        let active = self.model.active_section == section;
        let label_color = if active {
            theme::text_strong()
        } else {
            theme::text_body()
        };
        let icon_color = if active {
            theme::accent()
        } else {
            theme::text_muted()
        };
        div()
            .id(format!("nav-{}", section.id()))
            .w_full()
            .h(px(32.))
            .flex_shrink_0()
            .px(px(9.))
            .flex()
            .items_center()
            .gap(px(9.))
            .rounded(px(7.))
            .bg(if active {
                theme::surface_hover()
            } else {
                theme::transparent()
            })
            .cursor_pointer()
            .hover(|style| style.bg(theme::surface_raised()))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.enter_section(section, window, cx);
            }))
            .child(theme::icon(section_icon(section), 15., icon_color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .font_medium()
                    .text_color(label_color)
                    .child(section.label()),
            )
            .when(section == AppSection::Fleet, |this| {
                this.child(
                    div()
                        .min_w(px(18.))
                        .h(px(18.))
                        .px(px(5.))
                        .rounded(px(5.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(if active {
                            theme::sidebar().opacity(0.75)
                        } else {
                            theme::surface()
                        })
                        .text_size(px(9.5))
                        .font_medium()
                        .text_color(if active {
                            theme::text_strong()
                        } else {
                            theme::text_muted()
                        })
                        .child(self.model.nodes.len().to_string()),
                )
            })
            .test_support()
            .into_any_element()
    }

    pub(super) fn sidebar_node(
        &self,
        index: usize,
        node: &NodeSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.model.selected_node == Some(index);
        let color = status_color(node.status);
        let latency = node
            .latency_ms
            .map(|value| format!("{value} ms"))
            .unwrap_or_default();
        div()
            .id(format!("sidebar-node-{}", node.id))
            .w_full()
            .h(px(30.))
            .flex_shrink_0()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded(px(6.))
            .bg(if selected {
                theme::surface_hover()
            } else {
                theme::transparent()
            })
            .cursor_pointer()
            .hover(|style| style.bg(theme::surface_raised()))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_node(index, cx);
            }))
            .child(
                div()
                    .size(px(10.))
                    .flex_shrink_0()
                    .rounded(px(999.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(color.opacity(0.16))
                    .child(div().size(px(5.)).rounded(px(999.)).bg(color)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(11.5))
                    .text_color(if selected {
                        theme::text_strong()
                    } else {
                        theme::text_body()
                    })
                    .child(node.name.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(9.))
                    .text_color(theme::text_faint())
                    .child(latency),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn sidebar_footer(&self) -> AnyElement {
        let unlocked = matches!(
            self.binding,
            RuntimeBinding::Demo | RuntimeBinding::Open { .. }
        );
        let (status_text, dot_color) = match &self.binding {
            RuntimeBinding::Demo | RuntimeBinding::Open { .. } => ("本地工作区", theme::success()),
            RuntimeBinding::Locked { .. } => ("工作区已锁定", theme::warning()),
            RuntimeBinding::Failed { .. } => ("工作区异常", theme::danger()),
        };
        v_flex()
            .p(px(12.))
            .gap(px(5.))
            .border_t_1()
            .border_color(theme::hairline_soft())
            .child(
                h_flex()
                    .items_center()
                    .gap(px(7.))
                    .child(theme::icon(
                        if unlocked {
                            IconName::ShieldCheck
                        } else {
                            IconName::Shield
                        },
                        14.,
                        dot_color,
                    ))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_medium()
                            .text_color(theme::text_body())
                            .child(status_text),
                    )
                    .child(div().flex_1())
                    .child(theme::icon(IconName::Lock, 12., theme::text_faint())),
            )
            .child(
                div()
                    .text_size(px(9.5))
                    .text_color(theme::text_faint())
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(self.workspace_hint()),
            )
            .into_any_element()
    }

    pub(super) fn top_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let section = self.model.active_section;
        TitleBar::new()
            .h(px(42.))
            .border_color(theme::hairline())
            .bg(theme::topbar())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pr(px(12.))
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme::text_faint())
                            .child("工作台"),
                    )
                    .child(theme::icon(
                        IconName::ChevronRight,
                        11.,
                        theme::text_faint(),
                    ))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_medium()
                            .text_color(theme::text_body())
                            .child(section.label()),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("open-command-palette")
                            .ghost()
                            .h(px(28.))
                            .px(px(8.))
                            .rounded(px(7.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_command_palette(window, cx);
                            }))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .child(theme::icon(IconName::Search, 12., theme::text_muted()))
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(theme::text_body())
                                            .child("命令"),
                                    )
                                    .child(
                                        div()
                                            .px(px(4.))
                                            .py(px(1.))
                                            .rounded(px(4.))
                                            .bg(theme::surface_raised())
                                            .text_size(px(9.))
                                            .text_color(theme::text_faint())
                                            .child(if cfg!(target_os = "macos") {
                                                "⌘K"
                                            } else {
                                                "Ctrl K"
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(9.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .bg(theme::surface())
                            .child(div().size(px(6.)).rounded(px(999.)).bg(theme::success()))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_muted())
                                    .child(self.workspace_title()),
                            ),
                    )
                    .when(
                        !matches!(self.binding, RuntimeBinding::Failed { .. }),
                        |this| {
                            this.child(
                                Button::new(if self.is_runtime_open() {
                                    "refresh-workspace"
                                } else {
                                    "reset-demo"
                                })
                                .ghost()
                                .h(px(28.))
                                .px(px(8.))
                                .rounded(px(7.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_model(cx);
                                }))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .child(theme::icon(
                                            IconName::RefreshCw,
                                            12.,
                                            theme::text_muted(),
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(theme::text_body())
                                                .child("刷新"),
                                        ),
                                ),
                            )
                        },
                    ),
            )
            .into_any_element()
    }

    pub(super) fn module_page(&self, section: AppSection, cx: &mut Context<Self>) -> AnyElement {
        let copy = module_copy(section);
        let selected = self.model.selected().cloned();
        let online = selected.as_ref().is_some_and(NodeSummary::is_online);
        let accent = match section {
            AppSection::System => theme::warning(),
            AppSection::Ai => theme::violet(),
            _ => theme::accent(),
        };

        v_flex()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .bg(theme::gradient(165., theme::canvas_top(), theme::canvas()))
            .child(ambient_rings())
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .p(px(22.))
                    .gap(px(16.))
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_end()
                            .justify_between()
                            .gap(px(16.))
                            .child(
                                v_flex()
                                    .gap(px(4.))
                                    .child(eyebrow(copy.eyebrow))
                                    .child(
                                        div()
                                            .text_size(px(24.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child(copy.title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(theme::text_muted())
                                            .child(copy.summary),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .when_some(selected.clone(), |this, node| {
                                        this.child(node_context_chip(&node))
                                    })
                                    .child(
                                        Button::new("back-to-fleet")
                                            .outline()
                                            .h(px(32.))
                                            .px(px(12.))
                                            .rounded(px(9.))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.model.select_section(AppSection::Fleet);
                                                cx.notify();
                                            }))
                                            .child(
                                                h_flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .child(theme::icon(
                                                        IconName::ArrowLeft,
                                                        13.,
                                                        theme::text_body(),
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_size(px(12.))
                                                            .font_medium()
                                                            .text_color(theme::text_body())
                                                            .child("返回机群总览"),
                                                    ),
                                            ),
                                    ),
                            ),
                    )
                    .when(!online, |this| {
                        this.child(offline_module_banner(selected.as_ref()))
                    })
                    .child(
                        div()
                            .relative()
                            .flex_shrink_0()
                            .w_full()
                            .overflow_hidden()
                            .rounded(px(16.))
                            .border_1()
                            .border_color(theme::hairline())
                            .bg(theme::gradient(150., theme::surface_raised(), theme::surface()))
                            .opacity(if online { 1. } else { 0.6 })
                            .child(orbital_arcs(accent))
                            .child(
                                v_flex()
                                    .relative()
                                    .p(px(20.))
                                    .gap(px(16.))
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(12.))
                                            .child(
                                                div()
                                                    .size(px(42.))
                                                    .flex_shrink_0()
                                                    .rounded(px(12.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .bg(accent.opacity(0.12))
                                                    .border_1()
                                                    .border_color(accent.opacity(0.22))
                                                    .child(theme::icon(copy.icon, 20., accent)),
                                            )
                                            .child(
                                                v_flex()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .gap(px(4.))
                                                    .child(
                                                        h_flex()
                                                            .items_center()
                                                            .gap(px(8.))
                                                            .child(
                                                                div()
                                                                    .text_size(px(17.))
                                                                    .font_semibold()
                                                                    .text_color(theme::text_strong())
                                                                    .child(copy.hero),
                                                            )
                                                            .child(
                                                                div()
                                                                    .px(px(8.))
                                                                    .py(px(2.))
                                                                    .rounded(px(999.))
                                                                    .bg(accent.opacity(0.12))
                                                                    .border_1()
                                                                    .border_color(accent.opacity(0.22))
                                                                    .text_size(px(9.5))
                                                                    .font_medium()
                                                                    .text_color(accent)
                                                                    .child("原生模块 · 接入中"),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(11.5))
                                                            .text_color(theme::text_muted())
                                                            .child(section.phase_note()),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .gap(px(12.))
                                            .children(copy.chips.into_iter().map(|feature| {
                                                feature_tile(feature, accent)
                                            })),
                                    ),
                            ),
                    )
                    .child(module_note(section)),
            )
            .into_any_element()
    }

    pub(super) fn status_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.model.selected();
        let (dot, status_text) = match selected {
            Some(node) => (
                status_color(node.status),
                format!("{} · {}", node.name, node.status.label()),
            ),
            None => (theme::text_faint(), "未选择节点".to_owned()),
        };
        let workspace_state = match &self.binding {
            RuntimeBinding::Demo => "本地工作区 · 预览",
            RuntimeBinding::Open { .. } => "本地工作区已解锁",
            _ => "本地工作区",
        };
        let _ = cx;
        h_flex()
            .h(px(28.))
            .flex_shrink_0()
            .px(px(14.))
            .gap(px(12.))
            .items_center()
            .bg(theme::sidebar())
            .border_t_1()
            .border_color(theme::hairline())
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().size(px(5.)).rounded(px(999.)).bg(theme::success()))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_muted())
                            .child(workspace_state),
                    ),
            )
            .child(vertical_separator())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(10.))
                    .text_color(theme::text_faint())
                    .child(self.model.activity.clone()),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().size(px(6.)).rounded(px(999.)).bg(dot))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_muted())
                            .child(status_text),
                    ),
            )
            .child(vertical_separator())
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(theme::text_faint())
                    .child("Native Rust · GPUI"),
            )
            .into_any_element()
    }

    pub(super) fn locked_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let background = theme::canvas();
        let foreground = theme::text_strong();
        let muted = theme::text_muted();
        let input = self
            .password_input
            .as_ref()
            .expect("locked shell requires password input");
        let has_vault = matches!(
            self.runtime_status(),
            Some(RuntimeStatus::Locked {
                has_vault: true,
                ..
            })
        );
        let data_dir = match &self.binding {
            RuntimeBinding::Locked { runtime } => runtime.paths().data_dir.display().to_string(),
            _ => String::new(),
        };

        v_flex()
            .relative()
            .size_full()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .bg(theme::gradient(160., theme::canvas_top(), background))
            .text_color(foreground)
            .child(ambient_rings())
            .child(
                v_flex()
                    .relative()
                    .w(px(440.))
                    .p(px(30.))
                    .gap(px(18.))
                    .rounded(px(18.))
                    .border_1()
                    .border_color(theme::hairline_strong())
                    .bg(theme::gradient(155., theme::surface_raised(), theme::surface()))
                    .child(
                        h_flex()
                            .gap(px(11.))
                            .items_center()
                            .child(theme::brand_tile(38.))
                            .child(
                                v_flex()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(foreground)
                                            .child("OrbitDesk"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(theme::text_faint())
                                            .child("星轨工作台"),
                                    ),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap(px(5.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_semibold()
                                    .text_color(foreground)
                                    .child("解锁本地工作区"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(muted)
                                    .child(if has_vault {
                                        "此工作区受本地加密金库保护。输入工作区密码，密钥只在本机内存中解开。"
                                    } else {
                                        "此工作区仍需输入密码解锁。首次解锁会验证旧密钥并升级为本地加密金库。"
                                    }),
                            ),
                    )
                    .child(Input::new(input).id("workspace-password").w_full())
                    .when_some(self.unlock_error.clone(), |this, error| {
                        this.child(
                            div()
                                .w_full()
                                .p(px(10.))
                                .rounded(px(9.))
                                .border_1()
                                .border_color(theme::danger().opacity(0.35))
                                .bg(theme::danger().opacity(0.08))
                                .child(
                                    Label::new(error)
                                        .id("unlock-error")
                                        .text_size(px(11.5))
                                        .text_color(theme::danger()),
                                ),
                        )
                    })
                    .child(
                        Button::new("unlock-workspace")
                            .primary()
                            .w_full()
                            .h(px(36.))
                            .rounded(px(9.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.try_unlock(window, cx);
                            }))
                            .label("解锁工作区"),
                    )
                    .child(
                        h_flex()
                            .items_start()
                            .gap(px(6.))
                            .child(theme::icon(
                                IconName::Database,
                                12.,
                                theme::text_faint(),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(data_dir),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn failed_view(&self, message: &str, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .relative()
            .size_full()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .bg(theme::gradient(160., theme::canvas_top(), theme::canvas()))
            .text_color(theme::text_strong())
            .child(ambient_rings())
            .child(
                v_flex()
                    .relative()
                    .w(px(480.))
                    .p(px(28.))
                    .gap(px(14.))
                    .rounded(px(18.))
                    .border_1()
                    .border_color(theme::hairline_strong())
                    .bg(theme::gradient(
                        155.,
                        theme::surface_raised(),
                        theme::surface(),
                    ))
                    .child(
                        h_flex()
                            .gap(px(11.))
                            .items_center()
                            .child(
                                div()
                                    .size(px(38.))
                                    .rounded(px(10.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(theme::danger().opacity(0.10))
                                    .border_1()
                                    .border_color(theme::danger().opacity(0.22))
                                    .child(theme::icon(
                                        IconName::CircleAlert,
                                        18.,
                                        theme::danger(),
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(17.))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child("无法打开本地工作区"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::text_muted())
                            .child("没有修改旧工作区数据。请检查数据目录权限或修复后重新启动。"),
                    )
                    .child(
                        div()
                            .w_full()
                            .p(px(10.))
                            .rounded(px(9.))
                            .border_1()
                            .border_color(theme::danger().opacity(0.25))
                            .bg(theme::danger().opacity(0.08))
                            .text_size(px(11.))
                            .text_color(theme::danger())
                            .child(message.to_owned()),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(theme::icon(IconName::Database, 12., theme::text_faint()))
                            .child(
                                div()
                                    .flex_1()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child(self.workspace_hint()),
                            ),
                    ),
            )
            .into_any_element()
    }
}

pub(super) fn offline_module_banner(node: Option<&NodeSummary>) -> AnyElement {
    let name = node.map_or_else(|| "当前节点".to_owned(), |node| node.name.clone());
    h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .py(px(9.))
        .rounded(px(10.))
        .bg(theme::warning().opacity(0.08))
        .border_1()
        .border_color(theme::warning().opacity(0.22))
        .child(theme::icon(IconName::Lock, 13., theme::warning()))
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme::warning())
                .child(format!(
                    "{name} 当前离线，远程模块已锁定。请先在机群总览恢复节点在线。"
                )),
        )
        .into_any_element()
}

pub(super) struct FeatureCopy {
    icon: IconName,
    title: &'static str,
    detail: &'static str,
}

pub(super) struct ModuleCopy {
    eyebrow: &'static str,
    title: &'static str,
    hero: &'static str,
    summary: &'static str,
    icon: IconName,
    chips: [FeatureCopy; 3],
}

pub(super) fn module_copy(section: AppSection) -> ModuleCopy {
    match section {
        AppSection::Files => ModuleCopy {
            eyebrow: "FILES",
            title: "文件工作台",
            hero: "SFTP 文件通道",
            summary: "通过 SFTP 浏览节点文件系统；富预览首版统一改为下载后用本机应用打开。",
            icon: IconName::FolderOpen,
            chips: [
                FeatureCopy {
                    icon: IconName::FolderOpen,
                    title: "远程文件浏览",
                    detail: "双栏目录导航、路径跳转与权限提示",
                },
                FeatureCopy {
                    icon: IconName::Download,
                    title: "传输队列",
                    detail: "并发受控的下载与上传任务进度",
                },
                FeatureCopy {
                    icon: IconName::ExternalLink,
                    title: "下载后本机打开",
                    detail: "由本机默认应用接管，不内置重型预览",
                },
            ],
        },
        AppSection::System => ModuleCopy {
            eyebrow: "SYSTEM",
            title: "系统中心",
            hero: "主机观测中心",
            summary: "只读盘点主机存储、网络、服务与容器状态，受控操作逐步开放。",
            icon: IconName::MonitorCog,
            chips: [
                FeatureCopy {
                    icon: IconName::Cpu,
                    title: "主机与进程",
                    detail: "系统负载、内存与关键进程快照",
                },
                FeatureCopy {
                    icon: IconName::Container,
                    title: "服务与容器",
                    detail: "systemd 单元与 Docker 容器状态",
                },
                FeatureCopy {
                    icon: IconName::Network,
                    title: "端口与网络",
                    detail: "监听端口、路由与连接诊断",
                },
            ],
        },
        AppSection::Ai => ModuleCopy {
            eyebrow: "AI",
            title: "AI 助手",
            hero: "受控智能助手",
            summary: "围绕当前节点上下文进行故障诊断与操作建议，执行前统一进入人工审批。",
            icon: IconName::Sparkles,
            chips: [
                FeatureCopy {
                    icon: IconName::Sparkles,
                    title: "上下文会话",
                    detail: "自动携带节点、终端与文件上下文",
                },
                FeatureCopy {
                    icon: IconName::Radar,
                    title: "故障诊断",
                    detail: "从日志与指标定位异常并给出步骤",
                },
                FeatureCopy {
                    icon: IconName::ShieldCheck,
                    title: "工具审批",
                    detail: "所有远程写操作逐条确认后执行",
                },
            ],
        },
        _ => unreachable!("module_page is only used for non-fleet, non-terminal sections"),
    }
}

pub(super) fn feature_tile(feature: FeatureCopy, accent: Hsla) -> AnyElement {
    v_flex()
        .flex_1()
        .min_w(px(0.))
        .p(px(14.))
        .gap(px(8.))
        .rounded(px(12.))
        .bg(theme::surface_inset().opacity(0.72))
        .border_1()
        .border_color(theme::hairline_soft())
        .child(
            div()
                .size(px(28.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .bg(accent.opacity(0.10))
                .child(theme::icon(feature.icon, 14., accent)),
        )
        .child(
            div()
                .text_size(px(12.5))
                .font_semibold()
                .text_color(theme::text_body())
                .child(feature.title),
        )
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme::text_faint())
                .child(feature.detail),
        )
        .into_any_element()
}

pub(super) fn module_note(section: AppSection) -> AnyElement {
    let note = match section {
        AppSection::Files => {
            "当前可先通过“打开服务器内网”访问节点内网服务；SFTP 传输队列接入后，下载与系统打开将统一到文件工作台。"
        }
        AppSection::System => {
            "只读盘点会先于任何写操作接入；受控操作会在终端中可见，并需要逐项人工确认。"
        }
        AppSection::Ai => "模型调用与工具执行分开授权，敏感凭据不会进入会话上下文。",
        _ => "",
    };
    h_flex()
        .flex_shrink_0()
        .items_start()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(11.))
        .border_1()
        .border_color(theme::hairline_soft())
        .bg(theme::surface().opacity(0.6))
        .child(theme::icon(IconName::Info, 13., theme::text_faint()))
        .child(
            div()
                .flex_1()
                .text_size(px(10.5))
                .text_color(theme::text_faint())
                .child(note),
        )
        .into_any_element()
}

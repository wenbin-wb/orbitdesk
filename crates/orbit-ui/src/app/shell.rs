//! 应用壳层：侧栏、顶栏、状态栏、锁定/错误页与模块页。

use super::*;

impl OrbitShell {
    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.sidebar_collapsed {
            return self.sidebar_rail(cx);
        }
        let (workspace_label, workspace_dot) = match &self.binding {
            RuntimeBinding::Demo => ("预览工作区", theme::success()),
            RuntimeBinding::Open { .. } => ("本地工作区", theme::success()),
            RuntimeBinding::Locked { .. } => ("工作区已锁定", theme::warning()),
            RuntimeBinding::Failed { .. } => ("工作区异常", theme::danger()),
        };
        let workspace_icon = match &self.binding {
            RuntimeBinding::Demo | RuntimeBinding::Open { .. } => IconName::ShieldCheck,
            RuntimeBinding::Locked { .. } | RuntimeBinding::Failed { .. } => IconName::Lock,
        };
        v_flex()
            .w(theme::density_px(208., 224.))
            .h_full()
            .flex_shrink_0()
            .bg(theme::shell())
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(14.))
                    .child(theme::brand_tile(28.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child("OrbitDesk"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("collapse-sidebar")
                            .size(px(26.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::tab_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sidebar_collapsed = true;
                                this.persist_sidebar_collapsed();
                                cx.notify();
                            }))
                            .child(theme::icon(
                                IconName::PanelLeftClose,
                                15.,
                                theme::text_faint(),
                            ))
                            .test_support(),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .px(px(12.))
                    .gap(px(2.))
                    .child(sidebar_caption("工作台"))
                    .children(
                        self.desktop
                            .apps
                            .visible_sections()
                            .into_iter()
                            .map(|section| self.nav_item(section, cx)),
                    )
                    .child(sidebar_caption("工具"))
                    .child(
                        div()
                            .id("sidebar-forwards")
                            .w_full()
                            .h(px(36.))
                            .flex_shrink_0()
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::surface_raised()))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_port_forward_dialog(window, cx);
                            }))
                            .child(theme::icon(
                                IconName::ArrowLeftRight,
                                18.,
                                theme::text_muted(),
                            ))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .text_color(theme::text_muted())
                                    .child("端口转发"),
                            )
                            .test_support(),
                    )
                    .child(
                        div()
                            .id("sidebar-proxies")
                            .w_full()
                            .h(px(36.))
                            .flex_shrink_0()
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::surface_raised()))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_proxy_dialog(window, cx);
                            }))
                            .child(theme::icon(IconName::Globe, 18., theme::text_muted()))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .text_color(theme::text_muted())
                                    .child("网络代理"),
                            )
                            .test_support(),
                    )
                    .child(
                        div()
                            .id("sidebar-backup")
                            .w_full()
                            .h(px(36.))
                            .flex_shrink_0()
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::surface_raised()))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_backup_export(window, cx);
                            }))
                            .child(theme::icon(IconName::Archive, 18., theme::text_muted()))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .text_color(theme::text_muted())
                                    .child("备份与恢复"),
                            )
                            .test_support(),
                    ),
            )
            .child(
                v_flex()
                    .mx(px(12.))
                    .mb(px(10.))
                    .px(px(12.))
                    .py(px(10.))
                    .gap(px(5.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(theme::hairline_soft())
                    .bg(theme::surface().opacity(0.72))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(7.))
                            .child(div().size(px(6.)).rounded(px(999.)).bg(workspace_dot))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_medium()
                                    .text_color(theme::text_body())
                                    .child(workspace_label),
                            )
                            .child(div().flex_1())
                            .child(theme::icon(workspace_icon, 12., theme::text_faint())),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child(format!(
                                "{} 台主机 · {} 在线",
                                self.model.nodes.len(),
                                self.model.online_count()
                            )),
                    ),
            )
            .child(
                h_flex()
                    .px(px(12.))
                    .pb(px(12.))
                    .gap(px(6.))
                    .child(
                        div()
                            .id("open-settings")
                            .size(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme::hairline_soft())
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::surface_raised()))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(window, cx);
                            }))
                            .child(theme::icon(IconName::Settings, 14., theme::text_muted()))
                            .test_support(),
                    )
                    .child(
                        div()
                            .id("sidebar-refresh")
                            .size(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme::hairline_soft())
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::surface_raised()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_model(cx);
                            }))
                            .child(theme::icon(IconName::RefreshCw, 14., theme::text_muted()))
                            .test_support(),
                    )
                    .child(div().flex_1()),
            )
            .into_any_element()
    }

    fn sidebar_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let workspace_dot = match &self.binding {
            RuntimeBinding::Demo | RuntimeBinding::Open { .. } => theme::success(),
            RuntimeBinding::Locked { .. } => theme::warning(),
            RuntimeBinding::Failed { .. } => theme::danger(),
        };
        let mut rail = v_flex()
            .w(px(60.))
            .h_full()
            .flex_shrink_0()
            .items_center()
            .pt(px(12.))
            .pb(px(10.))
            .gap(px(2.))
            .bg(theme::shell())
            .child(theme::brand_tile(28.))
            .child(div().h(px(8.)))
            .child(
                div()
                    .id("expand-sidebar")
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::tab_hover()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar_collapsed = false;
                        this.persist_sidebar_collapsed();
                        cx.notify();
                    }))
                    .child(theme::icon(
                        IconName::PanelLeftOpen,
                        17.,
                        theme::text_muted(),
                    ))
                    .test_support(),
            )
            .child(div().h(px(6.)));
        for section in self.desktop.apps.visible_sections() {
            let active = self.model.active_section == section;
            rail = rail.child(
                self.rail_item(
                    format!("nav-{}", section.id()),
                    section_icon(section),
                    active,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.enter_section(section, window, cx);
                }))
                .test_support(),
            );
        }
        rail.child(
            div()
                .w(px(26.))
                .h(px(1.))
                .my(px(6.))
                .bg(theme::hairline_soft()),
        )
        .child(
            self.rail_item(
                "sidebar-forwards".to_owned(),
                IconName::ArrowLeftRight,
                false,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_port_forward_dialog(window, cx);
            }))
            .test_support(),
        )
        .child(
            self.rail_item("sidebar-proxies".to_owned(), IconName::Globe, false)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_proxy_dialog(window, cx);
                }))
                .test_support(),
        )
        .child(
            self.rail_item("sidebar-backup".to_owned(), IconName::Archive, false)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_backup_export(window, cx);
                }))
                .test_support(),
        )
        .child(div().flex_1())
        .child(
            div()
                .id("sidebar-workspace-status")
                .size(px(30.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .border_1()
                .border_color(theme::hairline_soft())
                .child(div().size(px(8.)).rounded(px(999.)).bg(workspace_dot))
                .test_support(),
        )
        .child(div().h(px(4.)))
        .child(
            self.rail_item("open-settings".to_owned(), IconName::Settings, false)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_settings(window, cx);
                }))
                .test_support(),
        )
        .child(
            self.rail_item("sidebar-refresh".to_owned(), IconName::RefreshCw, false)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.refresh_model(cx);
                }))
                .test_support(),
        )
        .into_any_element()
    }

    fn rail_item(&self, id: String, icon: IconName, active: bool) -> Stateful<Div> {
        div()
            .id(id)
            .size(px(36.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .when(active, |this| this.bg(theme::surface_hover()))
            .cursor_pointer()
            .hover(|style| style.bg(theme::surface_raised()))
            .child(theme::icon(
                icon,
                18.,
                if active {
                    theme::text_strong()
                } else {
                    theme::text_muted()
                },
            ))
    }

    pub(super) fn persist_sidebar_collapsed(&self) {
        if let Some(runtime) = self.open_runtime() {
            save_sidebar_collapsed(&runtime, self.sidebar_collapsed);
        }
    }

    pub(super) fn sidebar_width(&self) -> f32 {
        if self.sidebar_collapsed {
            60.
        } else {
            theme::density_value(208., 224.)
        }
    }

    pub(super) fn nav_item(&self, section: AppSection, cx: &mut Context<Self>) -> AnyElement {
        let active = self.model.active_section == section;
        div()
            .id(format!("nav-{}", section.id()))
            .w_full()
            .h(theme::density_px(36., 42.))
            .flex_shrink_0()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(8.))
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
            .child(theme::icon(
                section_icon(section),
                18.,
                if active {
                    theme::text_strong()
                } else {
                    theme::text_muted()
                },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.5))
                    .font_medium()
                    .text_color(if active {
                        theme::text_strong()
                    } else {
                        theme::text_muted()
                    })
                    .child(nav_label(section)),
            )
            .when(section == AppSection::Fleet, |this| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(if active {
                            theme::text_body()
                        } else {
                            theme::text_faint()
                        })
                        .child(self.model.nodes.len().to_string()),
                )
            })
            .test_support()
            .into_any_element()
    }

    pub(super) fn session_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut rail = v_flex()
            .w(px(44.))
            .h_full()
            .flex_shrink_0()
            .items_center()
            .pt(px(10.))
            .pb(px(10.))
            .gap(px(2.))
            .bg(theme::canvas())
            .border_l_1()
            .border_color(theme::hairline_soft());
        for (section, icon, id) in [
            (AppSection::Snippets, IconName::Zap, "rail-snippets"),
            (AppSection::Logs, IconName::ScrollText, "rail-logs"),
            (
                AppSection::KnownHosts,
                IconName::BookLock,
                "rail-known-hosts",
            ),
        ] {
            let active = self.model.active_section == section;
            rail = rail.child(
                div()
                    .id(id)
                    .size(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(active, |this| this.bg(theme::surface_hover()))
                    .hover(|style| style.bg(theme::surface_raised()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.enter_section(section, window, cx);
                    }))
                    .child(theme::icon(
                        icon,
                        17.,
                        if active {
                            theme::text_strong()
                        } else {
                            theme::text_muted()
                        },
                    ))
                    .test_support(),
            );
        }
        rail = rail.child(
            div()
                .id("rail-settings")
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.))
                .cursor_pointer()
                .hover(|style| style.bg(theme::surface_raised()))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_settings(window, cx);
                }))
                .child(theme::icon(IconName::Settings, 17., theme::text_muted()))
                .test_support(),
        );
        rail.child(div().flex_1())
            .child(
                div()
                    .id("back-to-fleet")
                    .size(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::surface_raised()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.select_section(AppSection::Fleet);
                        cx.notify();
                    }))
                    .child(theme::icon(IconName::ArrowLeft, 17., theme::text_muted()))
                    .test_support(),
            )
            .into_any_element()
    }

    pub(super) fn top_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let section = self.model.active_section;
        let session_open = section != AppSection::Fleet;
        let selected = self.model.selected();
        let tab_title = match section {
            AppSection::Fleet | AppSection::Sync | AppSection::RemoteDesktop | AppSection::Apps => {
                nav_label(section).to_owned()
            }
            _ => selected
                .map(|node| node.name.clone())
                .unwrap_or_else(|| nav_label(section).to_owned()),
        };
        let tab_dot = if section == AppSection::Sync || section == AppSection::Apps {
            theme::accent()
        } else if section == AppSection::RemoteDesktop {
            match &self.remote_desktop.phase {
                super::remote_desktop::RemoteDesktopPhase::Connected => theme::success(),
                super::remote_desktop::RemoteDesktopPhase::Connecting
                | super::remote_desktop::RemoteDesktopPhase::Reconnecting(_) => theme::warning(),
                super::remote_desktop::RemoteDesktopPhase::Failed(_)
                | super::remote_desktop::RemoteDesktopPhase::Closed => theme::danger(),
                super::remote_desktop::RemoteDesktopPhase::Disconnected
                | super::remote_desktop::RemoteDesktopPhase::Idle => theme::text_faint(),
            }
        } else {
            selected
                .map(|node| status_color(node.status))
                .unwrap_or(theme::text_faint())
        };

        let icon_button = |id: &'static str, icon: IconName| {
            div()
                .id(id)
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|style| style.bg(theme::tab_hover()))
                .child(theme::icon(icon, 16., theme::text_muted()))
                .test_support()
        };

        TitleBar::new()
            .h(px(40.))
            .border_color(theme::shell())
            .bg(theme::shell())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pr(px(10.))
                    .items_center()
                    .gap(px(6.))
                    .child(
                        icon_button(
                            "toggle-sidebar",
                            if self.sidebar_collapsed {
                                IconName::PanelLeftOpen
                            } else {
                                IconName::PanelLeftClose
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sidebar_collapsed = !this.sidebar_collapsed;
                            this.persist_sidebar_collapsed();
                            cx.notify();
                        })),
                    )
                    .when(session_open, |this| {
                        this.child(
                            h_flex()
                                .h(px(28.))
                                .pl(px(9.))
                                .pr(px(5.))
                                .gap(px(8.))
                                .items_center()
                                .rounded(px(8.))
                                .bg(theme::tab_active())
                                .child(theme::icon(section_icon(section), 14., theme::text_body()))
                                .child(
                                    div()
                                        .max_w(px(180.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(12.))
                                        .font_medium()
                                        .text_color(theme::text_strong())
                                        .child(tab_title),
                                )
                                .child(div().size(px(6.)).rounded(px(999.)).bg(tab_dot))
                                .child(
                                    div()
                                        .id("close-session-tab")
                                        .size(px(20.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(5.))
                                        .cursor_pointer()
                                        .hover(|style| style.bg(theme::tab_close_hot()))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.model.select_section(AppSection::Fleet);
                                            cx.notify();
                                        }))
                                        .child(theme::icon(IconName::X, 12., theme::text_muted()))
                                        .test_support(),
                                ),
                        )
                    })
                    .child(
                        icon_button("topbar-new-node", IconName::Plus).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.open_create_node(window, cx);
                            },
                        )),
                    )
                    .child(div().flex_1())
                    .child(icon_button("open-app-launcher", IconName::Rocket).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.open_app_launcher(window, cx);
                        }),
                    ))
                    .child(
                        icon_button(
                            "open-notifications",
                            if self.desktop.notification_policy.do_not_disturb {
                                IconName::BellOff
                            } else if self.desktop.unread_notification_count() > 0 {
                                IconName::BellDot
                            } else {
                                IconName::Bell
                            },
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_notification_center(window, cx);
                        })),
                    )
                    .child(
                        icon_button("open-command-palette", IconName::Search).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.open_command_palette(window, cx);
                            }),
                        ),
                    )
                    .child(div().w(px(4.))),
            )
            .into_any_element()
    }

    #[allow(dead_code)]
    pub(super) fn module_page(&self, section: AppSection, cx: &mut Context<Self>) -> AnyElement {
        let copy = module_copy(section);
        let selected = self.model.selected().cloned();
        let online = selected.as_ref().is_some_and(NodeSummary::is_online);
        let accent = match section {
            AppSection::System => theme::warning(),
            AppSection::Ai => theme::violet(),
            _ => theme::accent(),
        };

        h_flex()
            .relative()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .items_start()
            .overflow_hidden()
            .bg(theme::canvas())
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_w(px(0.))
                    .min_h_0()
                    .h_full()
                    .p(px(24.))
                    .gap(px(14.))
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .gap(px(16.))
                            .child(
                                v_flex()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .text_size(px(18.))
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
                                    }),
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
                                            .rounded(px(10.))
                            .border_1()
                                            .border_color(theme::hairline_soft())
                                            .bg(theme::surface())
                            .opacity(if online { 1. } else { 0.6 })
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
                                                            .rounded(px(10.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                            .bg(theme::surface_raised())
                                                    .border_1()
                                                            .border_color(theme::hairline())
                                                            .child(theme::icon(
                                                                copy.icon,
                                                                20.,
                                                                theme::text_body(),
                                                            )),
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
                                                                    .rounded(px(6.))
                                                                    .bg(theme::surface_raised())
                                                                    .border_1()
                                                                    .border_color(theme::hairline())
                                                                    .text_size(px(9.5))
                                                                    .font_medium()
                                                                    .text_color(theme::text_muted())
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
            .child(self.session_rail(cx))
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
            .bg(background)
            .text_color(foreground)
            .child(
                v_flex()
                    .relative()
                    .w(px(420.))
                    .p(px(26.))
                    .gap(px(16.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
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
            .bg(theme::canvas())
            .text_color(theme::text_strong())
            .child(
                v_flex()
                    .relative()
                    .w(px(480.))
                    .p(px(24.))
                    .gap(px(14.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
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

pub(super) fn nav_label(section: AppSection) -> &'static str {
    match section {
        AppSection::Fleet => "主机",
        AppSection::Terminal => "终端",
        AppSection::Files => "文件",
        AppSection::Notes => "笔记",
        AppSection::System => "监控",
        AppSection::Logs => "会话日志",
        AppSection::KnownHosts => "已知主机",
        AppSection::Ai => "AI 助手",
        AppSection::Snippets => "快捷指令",
        AppSection::Trash => "回收站",
        AppSection::Sync => "同步与备份",
        AppSection::RemoteDesktop => "远程桌面",
        AppSection::Apps => "应用中心",
    }
}

fn sidebar_caption(label: &'static str) -> AnyElement {
    div()
        .px(px(8.))
        .pt(px(8.))
        .pb(px(4.))
        .text_size(px(10.5))
        .font_medium()
        .text_color(theme::text_faint())
        .child(label)
        .into_any_element()
}

pub(super) fn load_sidebar_collapsed(runtime: &NativeRuntime) -> bool {
    runtime
        .settings_blocking()
        .ok()
        .and_then(|settings| {
            settings
                .extra
                .get("ui.sidebarCollapsed")
                .and_then(serde_json::Value::as_bool)
        })
        .unwrap_or(false)
}

fn save_sidebar_collapsed(runtime: &NativeRuntime, collapsed: bool) {
    let _ = runtime.update_settings_blocking(move |settings| {
        settings.extra.insert(
            "ui.sidebarCollapsed".to_owned(),
            serde_json::Value::Bool(collapsed),
        );
    });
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
    title: &'static str,
    hero: &'static str,
    summary: &'static str,
    icon: IconName,
    chips: [FeatureCopy; 3],
}

pub(super) fn module_copy(section: AppSection) -> ModuleCopy {
    match section {
        AppSection::Files => ModuleCopy {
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

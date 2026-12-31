//! 跨页面复用的 UI 基础件、徽标与 gate 面板。

use super::*;

pub(super) fn icon_tile(icon: IconName, tone: Hsla, size: f32) -> AnyElement {
    div()
        .size(px(size))
        .flex_shrink_0()
        .rounded(px(size * 0.27))
        .flex()
        .items_center()
        .justify_center()
        .bg(tone.opacity(0.10))
        .border_1()
        .border_color(tone.opacity(0.22))
        .child(theme::icon(icon, size * 0.42, tone))
        .into_any_element()
}

pub(super) fn notice_banner(
    tone: Hsla,
    icon: IconName,
    message: impl Into<SharedString>,
) -> AnyElement {
    h_flex()
        .w_full()
        .flex_shrink_0()
        .items_center()
        .gap(px(7.))
        .px(px(10.))
        .py(px(7.))
        .rounded(px(8.))
        .bg(tone.opacity(0.08))
        .border_1()
        .border_color(tone.opacity(0.20))
        .child(theme::icon(icon, 13., tone))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(10.5))
                .text_color(tone)
                .child(message.into()),
        )
        .into_any_element()
}

fn gate_layout(tile: AnyElement, title: &'static str, detail: &'static str) -> AnyElement {
    v_flex()
        .flex_1()
        .min_h(px(0.))
        .w_full()
        .rounded(px(12.))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::surface())
        .items_center()
        .justify_center()
        .gap(px(10.))
        .child(tile)
        .child(
            div()
                .text_size(px(14.))
                .font_semibold()
                .text_color(theme::text_strong())
                .child(title),
        )
        .child(
            div()
                .max_w(px(420.))
                .text_center()
                .text_size(px(10.5))
                .text_color(theme::text_muted())
                .child(detail),
        )
        .into_any_element()
}

pub(super) fn gate_panel(title: &'static str, detail: &'static str, icon: IconName) -> AnyElement {
    gate_layout(icon_tile(icon, theme::text_muted(), 44.), title, detail)
}

pub(super) fn gate_panel_tinted(
    icon: IconName,
    tone: Hsla,
    title: &'static str,
    detail: &'static str,
) -> AnyElement {
    gate_layout(icon_tile(icon, tone, 46.), title, detail)
}

pub(super) fn status_color(status: NodeStatus) -> Hsla {
    match status {
        NodeStatus::Online => theme::success(),
        NodeStatus::Offline => theme::danger(),
        NodeStatus::Unchecked => theme::warning(),
    }
}

pub(super) fn section_icon(section: AppSection) -> IconName {
    match section {
        AppSection::Fleet => IconName::LayoutDashboard,
        AppSection::Terminal => IconName::SquareTerminal,
        AppSection::Files => IconName::FolderOpen,
        AppSection::System => IconName::MonitorCog,
        AppSection::Ai => IconName::Sparkles,
    }
}

pub(super) fn eyebrow(label: impl Into<SharedString>) -> AnyElement {
    h_flex()
        .items_center()
        .gap(px(6.))
        .child(div().size(px(5.)).rounded(px(999.)).bg(theme::accent()))
        .child(
            div()
                .text_size(px(10.))
                .font_semibold()
                .text_color(theme::accent())
                .child(label.into()),
        )
        .into_any_element()
}

pub(super) fn meta_chip(label: impl Into<SharedString>) -> AnyElement {
    div()
        .max_w(px(180.))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .px(px(7.))
        .py(px(2.))
        .rounded(px(6.))
        .bg(theme::surface_raised())
        .border_1()
        .border_color(theme::hairline_soft())
        .text_size(px(9.5))
        .text_color(theme::text_muted())
        .child(label.into())
        .into_any_element()
}

pub(super) fn hairline() -> Div {
    div()
        .w_full()
        .h(px(1.))
        .flex_shrink_0()
        .bg(theme::hairline_soft())
}

pub(super) fn vertical_separator() -> Div {
    div()
        .w(px(1.))
        .h(px(11.))
        .flex_shrink_0()
        .bg(theme::hairline())
}

pub(super) fn status_badge(status: NodeStatus) -> AnyElement {
    let color = status_color(status);
    h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(5.))
        .px(px(7.))
        .py(px(2.))
        .rounded(px(999.))
        .bg(color.opacity(0.10))
        .border_1()
        .border_color(color.opacity(0.20))
        .child(div().size(px(5.)).rounded(px(999.)).bg(color))
        .child(
            div()
                .text_size(px(9.5))
                .font_medium()
                .text_color(color)
                .child(status.label()),
        )
        .into_any_element()
}

pub(super) fn detail_action(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    enabled: bool,
) -> Stateful<Div> {
    let base = div()
        .id(id)
        .flex_1()
        .min_w(px(0.))
        .h(px(30.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(9.))
        .border_1()
        .border_color(if enabled {
            theme::hairline()
        } else {
            theme::hairline_soft()
        })
        .bg(if enabled {
            theme::surface_raised()
        } else {
            theme::surface_inset()
        });
    let base = if enabled {
        base.cursor_pointer()
            .hover(|style| style.bg(theme::surface_hover()))
    } else {
        base
    };
    base.child(theme::icon(
        icon,
        13.,
        if enabled {
            theme::text_body()
        } else {
            theme::text_faint()
        },
    ))
    .child(
        div()
            .text_size(px(11.))
            .font_medium()
            .text_color(if enabled {
                theme::text_body()
            } else {
                theme::text_faint()
            })
            .child(label),
    )
}

pub(super) fn ambient_rings() -> AnyElement {
    div()
        .absolute()
        .top(px(-190.))
        .right(px(-150.))
        .size(px(560.))
        .rounded(px(999.))
        .border_1()
        .border_color(theme::accent().opacity(0.055))
        .child(
            div()
                .absolute()
                .top(px(70.))
                .right(px(70.))
                .size(px(420.))
                .rounded(px(999.))
                .border_1()
                .border_color(theme::accent().opacity(0.045)),
        )
        .into_any_element()
}

pub(super) fn orbital_arcs(color: Hsla) -> AnyElement {
    div()
        .absolute()
        .top(px(-44.))
        .right(px(-50.))
        .size(px(124.))
        .rounded(px(999.))
        .border_1()
        .border_color(color.opacity(0.10))
        .child(
            div()
                .absolute()
                .top(px(20.))
                .right(px(20.))
                .size(px(84.))
                .rounded(px(999.))
                .border_1()
                .border_color(color.opacity(0.07)),
        )
        .into_any_element()
}

pub(super) fn node_context_chip(node: &NodeSummary) -> AnyElement {
    h_flex()
        .items_center()
        .gap(px(6.))
        .px(px(10.))
        .py(px(5.))
        .rounded(px(999.))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::surface().opacity(0.65))
        .child(
            div()
                .size(px(6.))
                .rounded(px(999.))
                .bg(status_color(node.status)),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme::text_muted())
                .child(format!("当前节点 · {}", node.name)),
        )
        .into_any_element()
}

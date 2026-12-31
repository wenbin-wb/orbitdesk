use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Theme, ThemeMode};
use gpui_kit::*;

#[inline]
pub fn hex(value: u32) -> Hsla {
    rgba(value).into()
}

#[inline]
pub fn transparent() -> Hsla {
    hsla(0., 0., 0., 0.)
}

pub fn canvas() -> Hsla {
    hex(0x11151BFF)
}

pub fn canvas_top() -> Hsla {
    hex(0x131820FF)
}

pub fn sidebar() -> Hsla {
    hex(0x181C23FF)
}

pub fn topbar() -> Hsla {
    hex(0x181C23FF)
}

pub fn surface() -> Hsla {
    hex(0x1A1F27FF)
}

pub fn surface_raised() -> Hsla {
    hex(0x1F242DFF)
}

pub fn surface_hover() -> Hsla {
    hex(0x262C36FF)
}

pub fn surface_inset() -> Hsla {
    hex(0x0E1218FF)
}

pub fn hairline() -> Hsla {
    hex(0x2B323DFF)
}

pub fn hairline_soft() -> Hsla {
    hex(0x222831FF)
}

pub fn hairline_strong() -> Hsla {
    hex(0x3A4452FF)
}

pub fn text_strong() -> Hsla {
    hex(0xECEFF5FF)
}

pub fn text_body() -> Hsla {
    hex(0xCFD6E1FF)
}

pub fn text_muted() -> Hsla {
    hex(0x9AA5B4FF)
}

pub fn text_faint() -> Hsla {
    hex(0x6E7887FF)
}

pub fn accent() -> Hsla {
    hex(0x5CD8E8FF)
}

pub fn accent_bright() -> Hsla {
    hex(0x8BEAF4FF)
}

pub fn accent_ink() -> Hsla {
    hex(0x0B1016FF)
}

pub fn primary() -> Hsla {
    hex(0xE4E9F1FF)
}

pub fn primary_hover() -> Hsla {
    hex(0xF5F7FAFF)
}

pub fn primary_active() -> Hsla {
    hex(0xCFD6E1FF)
}

pub fn primary_ink() -> Hsla {
    hex(0x11151BFF)
}

pub fn success() -> Hsla {
    hex(0x62CE88FF)
}

pub fn warning() -> Hsla {
    hex(0xE8C048FF)
}

pub fn danger() -> Hsla {
    hex(0xF07878FF)
}

pub fn violet() -> Hsla {
    hex(0xA896FFFF)
}

pub fn terminal_bg() -> Hsla {
    hex(0x0B0E13FF)
}

pub fn terminal_chrome() -> Hsla {
    hex(0x181C23FF)
}

pub fn group_color(index: usize) -> Hsla {
    const GROUP_COLORS: [u32; 6] = [
        0x5AA7E8FF, 0xA896FFFF, 0x62CE88FF, 0xE8C048FF, 0xE886C0FF, 0x5CD8E8FF,
    ];
    hex(GROUP_COLORS[index % GROUP_COLORS.len()])
}

pub fn gradient(angle: f32, from: Hsla, to: Hsla) -> Background {
    linear_gradient(
        angle,
        linear_color_stop(from, 0.),
        linear_color_stop(to, 1.),
    )
}

/// Installs the OrbitDesk design tokens on top of the GPUI Kit dark theme so
/// stock components (buttons, inputs, scrollbars) follow the same palette.
pub fn install(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.radius = px(10.);
        theme.radius_lg = px(16.);

        theme.background = canvas();
        theme.foreground = text_body();
        theme.border = hairline();
        theme.muted = surface_raised();
        theme.muted_foreground = text_muted();
        theme.popover = surface();
        theme.popover_foreground = text_strong();
        theme.overlay = hex(0x080B10CC);
        theme.selection = accent().opacity(0.25);
        theme.ring = accent();

        theme.primary = primary();
        theme.primary_hover = primary_hover();
        theme.primary_active = primary_active();
        theme.primary_foreground = primary_ink();

        theme.secondary = surface_raised();
        theme.secondary_hover = surface_hover();
        theme.secondary_active = surface_inset();
        theme.secondary_foreground = text_strong();

        theme.button = surface_raised();
        theme.button_hover = surface_hover();
        theme.button_active = surface_inset();
        theme.button_foreground = text_strong();
        theme.button_primary = primary();
        theme.button_primary_hover = primary_hover();
        theme.button_primary_active = primary_active();
        theme.button_primary_foreground = primary_ink();
        theme.button_secondary = surface_raised();
        theme.button_secondary_hover = surface_hover();
        theme.button_secondary_active = surface_inset();
        theme.button_secondary_foreground = text_strong();

        theme.sidebar = sidebar();
        theme.sidebar_foreground = text_body();
        theme.sidebar_accent = surface_hover();
        theme.sidebar_accent_foreground = text_strong();
        theme.sidebar_border = hairline();
        theme.title_bar = topbar();
        theme.title_bar_border = hairline();
        theme.status_bar = sidebar();
        theme.status_bar_border = hairline();

        theme.input = surface_raised();
        theme.colors.list = surface();
        theme.list_hover = surface_hover();
        theme.list_active = surface_hover();
        theme.list_active_border = accent().opacity(0.35);
        theme.accent = surface_hover();
        theme.accent_foreground = text_strong();

        theme.success = success();
        theme.warning = warning();
        theme.danger = danger();
        theme.info = accent();
        theme.skeleton = surface_raised();
        theme.scrollbar = surface_hover();
        theme.scrollbar_thumb = hairline_strong();
        theme.scrollbar_thumb_hover = accent().opacity(0.5);
    });
}

pub fn icon(name: IconName, size: f32, color: Hsla) -> Icon {
    Icon::new(name).size(px(size)).text_color(color)
}

/// The OrbitDesk brand mark, drawn with native primitives so its cyan/amber
/// palette survives GPUI's monochrome SVG tinting.
pub fn brand_tile(size: f32) -> AnyElement {
    let ring = size * 0.62;
    let core = (size * 0.26).max(3.0);
    let satellite = (size * 0.15).max(2.0);
    div()
        .relative()
        .flex_shrink_0()
        .size(px(size))
        .rounded(px(size * 0.28))
        .flex()
        .items_center()
        .justify_center()
        .bg(gradient(140., hex(0x124660FF), hex(0x0A1E35FF)))
        .border_1()
        .border_color(accent().opacity(0.32))
        .child(
            div()
                .relative()
                .size(px(ring))
                .rounded(px(999.))
                .border_1()
                .border_color(accent().opacity(0.85))
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(core)).rounded(px(999.)).bg(warning()))
                .child(
                    div()
                        .absolute()
                        .top(px(-satellite * 0.35))
                        .right(px(ring * 0.06))
                        .size(px(satellite))
                        .rounded(px(999.))
                        .bg(accent_bright()),
                ),
        )
        .into_any_element()
}

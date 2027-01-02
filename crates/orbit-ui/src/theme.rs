use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Theme, ThemeMode};
use gpui_kit::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AppearanceMode {
    #[default]
    Dark,
    Light,
    System,
}

impl AppearanceMode {
    pub const ALL: [Self; 3] = [Self::Dark, Self::Light, Self::System];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::System => "system",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Dark => "深色",
            Self::Light => "浅色",
            Self::System => "跟随系统",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            "system" => Some(Self::System),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UiDensity {
    #[default]
    Compact,
    Comfortable,
}

impl UiDensity {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Comfortable => "comfortable",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Compact => "紧凑",
            Self::Comfortable => "舒适",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "compact" => Some(Self::Compact),
            "comfortable" => Some(Self::Comfortable),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppearanceSettings {
    pub mode: AppearanceMode,
    pub high_contrast: bool,
    pub reduced_motion: bool,
    pub density: UiDensity,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            mode: AppearanceMode::Dark,
            high_contrast: false,
            reduced_motion: false,
            density: UiDensity::Compact,
        }
    }
}

static APPEARANCE_MODE: AtomicU8 = AtomicU8::new(0);
static RESOLVED_DARK: AtomicBool = AtomicBool::new(true);
static HIGH_CONTRAST: AtomicBool = AtomicBool::new(false);
static REDUCED_MOTION: AtomicBool = AtomicBool::new(false);
static UI_DENSITY: AtomicU8 = AtomicU8::new(0);

#[derive(Clone, Copy)]
struct Palette {
    canvas: u32,
    sidebar: u32,
    topbar: u32,
    shell: u32,
    surface: u32,
    surface_raised: u32,
    surface_hover: u32,
    surface_inset: u32,
    input_bg: u32,
    panel_stroke: u32,
    hairline: u32,
    hairline_soft: u32,
    hairline_strong: u32,
    window_stroke: u32,
    text_strong: u32,
    text_body: u32,
    text_muted: u32,
    text_faint: u32,
    accent: u32,
    accent_bright: u32,
    accent_ink: u32,
    primary: u32,
    primary_hover: u32,
    primary_active: u32,
    primary_ink: u32,
    success: u32,
    warning: u32,
    danger: u32,
    violet: u32,
    blue: u32,
    terminal_bg: u32,
    tab_hover: u32,
    tab_active: u32,
    tab_close_hot: u32,
}

const DARK_PALETTE: Palette = Palette {
    canvas: 0x11151BFF,
    sidebar: 0x181C23FF,
    topbar: 0x181C23FF,
    shell: 0x181C23FF,
    surface: 0x1F242DFF,
    surface_raised: 0x252B35FF,
    surface_hover: 0x3C4657FF,
    surface_inset: 0x0B0E13FF,
    input_bg: 0x1C2026FF,
    panel_stroke: 0x2F3743FF,
    hairline: 0x333C4AFF,
    hairline_soft: 0x262E3AFF,
    hairline_strong: 0x434E5FFF,
    window_stroke: 0x434E5FFF,
    text_strong: 0xE2E7EEFF,
    text_body: 0xD5DCE6FF,
    text_muted: 0x9EA8B6FF,
    text_faint: 0x717C8CFF,
    accent: 0xE2E7EEFF,
    accent_bright: 0xFFFFFFFF,
    accent_ink: 0x11151BFF,
    primary: 0xE2E7EEFF,
    primary_hover: 0xFFFFFFFF,
    primary_active: 0xCFD6E1FF,
    primary_ink: 0x11151BFF,
    success: 0x62CE88FF,
    warning: 0xE8C048FF,
    danger: 0xF07878FF,
    violet: 0xB08CF0FF,
    blue: 0x6EA0F0FF,
    terminal_bg: 0x0B0E13FF,
    tab_hover: 0x282F3AFF,
    tab_active: 0x3B4657FF,
    tab_close_hot: 0x475365FF,
};

const LIGHT_PALETTE: Palette = Palette {
    canvas: 0xF2F5F9FF,
    sidebar: 0xEAEFF5FF,
    topbar: 0xEAEFF5FF,
    shell: 0xEAEFF5FF,
    surface: 0xFFFFFFFF,
    surface_raised: 0xF4F7FAFF,
    surface_hover: 0xDCE5F0FF,
    surface_inset: 0xE8EDF3FF,
    input_bg: 0xFFFFFFFF,
    panel_stroke: 0xC7D1DDFF,
    hairline: 0xC2CCD9FF,
    hairline_soft: 0xDDE4EDFF,
    hairline_strong: 0xA8B5C6FF,
    window_stroke: 0xA9B6C7FF,
    text_strong: 0x172231FF,
    text_body: 0x273548FF,
    text_muted: 0x526277FF,
    text_faint: 0x748296FF,
    accent: 0x172231FF,
    accent_bright: 0x172231FF,
    accent_ink: 0xFFFFFFFF,
    primary: 0x26364BFF,
    primary_hover: 0x344A65FF,
    primary_active: 0x172433FF,
    primary_ink: 0xFFFFFFFF,
    success: 0x167A42FF,
    warning: 0xA96C00FF,
    danger: 0xC73535FF,
    violet: 0x694DB3FF,
    blue: 0x1D63B8FF,
    terminal_bg: 0x0B0E13FF,
    tab_hover: 0xE2E8F0FF,
    tab_active: 0xD4DFECFF,
    tab_close_hot: 0xC2D0E2FF,
};

fn palette() -> Palette {
    let mut palette = if RESOLVED_DARK.load(Ordering::Relaxed) {
        DARK_PALETTE
    } else {
        LIGHT_PALETTE
    };
    if HIGH_CONTRAST.load(Ordering::Relaxed) {
        if RESOLVED_DARK.load(Ordering::Relaxed) {
            palette.canvas = 0x090C11FF;
            palette.sidebar = 0x10151CFF;
            palette.topbar = 0x10151CFF;
            palette.shell = 0x10151CFF;
            palette.surface = 0x171D26FF;
            palette.surface_raised = 0x202834FF;
            palette.surface_hover = 0x344256FF;
            palette.surface_inset = 0x05070AFF;
            palette.input_bg = 0x12171EFF;
            palette.panel_stroke = 0x66758AFF;
            palette.hairline = 0x75859BFF;
            palette.hairline_soft = 0x536176FF;
            palette.hairline_strong = 0xA9B7CAFF;
            palette.window_stroke = 0xC2CEE0FF;
            palette.text_strong = 0xFFFFFFFF;
            palette.text_body = 0xF1F5FAFF;
            palette.text_muted = 0xD0D9E5FF;
            palette.text_faint = 0xB7C2D1FF;
        } else {
            palette.canvas = 0xFFFFFFFF;
            palette.sidebar = 0xF1F4F8FF;
            palette.topbar = 0xF1F4F8FF;
            palette.shell = 0xF1F4F8FF;
            palette.surface = 0xFFFFFFFF;
            palette.surface_raised = 0xEEF2F7FF;
            palette.surface_hover = 0xD6E1EEFF;
            palette.surface_inset = 0xE3E9F1FF;
            palette.input_bg = 0xFFFFFFFF;
            palette.panel_stroke = 0x65768CFF;
            palette.hairline = 0x64758BFF;
            palette.hairline_soft = 0xAAB7C8FF;
            palette.hairline_strong = 0x3F5065FF;
            palette.window_stroke = 0x33465EFF;
            palette.text_strong = 0x0A111AFF;
            palette.text_body = 0x111B29FF;
            palette.text_muted = 0x2D3B4EFF;
            palette.text_faint = 0x43536AFF;
            palette.accent = 0x0A111AFF;
            palette.accent_bright = 0x0A111AFF;
            palette.primary_ink = 0xFFFFFFFF;
        }
    }
    palette
}

pub fn current_settings() -> AppearanceSettings {
    let mode = match APPEARANCE_MODE.load(Ordering::Relaxed) {
        1 => AppearanceMode::Light,
        2 => AppearanceMode::System,
        _ => AppearanceMode::Dark,
    };
    let density = match UI_DENSITY.load(Ordering::Relaxed) {
        1 => UiDensity::Comfortable,
        _ => UiDensity::Compact,
    };
    AppearanceSettings {
        mode,
        high_contrast: HIGH_CONTRAST.load(Ordering::Relaxed),
        reduced_motion: REDUCED_MOTION.load(Ordering::Relaxed),
        density,
    }
}

pub fn is_dark() -> bool {
    RESOLVED_DARK.load(Ordering::Relaxed)
}

pub fn motion_enabled() -> bool {
    !REDUCED_MOTION.load(Ordering::Relaxed)
}

pub fn density() -> UiDensity {
    current_settings().density
}

pub fn density_value(compact: f32, comfortable: f32) -> f32 {
    match density() {
        UiDensity::Compact => compact,
        UiDensity::Comfortable => comfortable,
    }
}

pub fn density_px(compact: f32, comfortable: f32) -> Pixels {
    px(density_value(compact, comfortable))
}

fn store_settings(settings: &AppearanceSettings) {
    APPEARANCE_MODE.store(
        match settings.mode {
            AppearanceMode::Dark => 0,
            AppearanceMode::Light => 1,
            AppearanceMode::System => 2,
        },
        Ordering::Relaxed,
    );
    HIGH_CONTRAST.store(settings.high_contrast, Ordering::Relaxed);
    REDUCED_MOTION.store(settings.reduced_motion, Ordering::Relaxed);
    UI_DENSITY.store(
        match settings.density {
            UiDensity::Compact => 0,
            UiDensity::Comfortable => 1,
        },
        Ordering::Relaxed,
    );
}

fn system_is_dark(cx: &App) -> bool {
    matches!(
        cx.window_appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

pub fn apply_settings(cx: &mut App, window: Option<&mut Window>, settings: &AppearanceSettings) {
    store_settings(settings);
    let dark = match settings.mode {
        AppearanceMode::Dark => {
            cx.set_window_appearance(Some(WindowAppearance::Dark));
            true
        }
        AppearanceMode::Light => {
            cx.set_window_appearance(Some(WindowAppearance::Light));
            false
        }
        AppearanceMode::System => {
            cx.set_window_appearance(None);
            system_is_dark(cx)
        }
    };
    RESOLVED_DARK.store(dark, Ordering::Relaxed);
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, window, cx);
    apply_tokens(cx);
}

pub fn sync_system_appearance(window: &mut Window, cx: &mut App) {
    let settings = current_settings();
    if settings.mode != AppearanceMode::System {
        return;
    }
    let dark = matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    if dark == RESOLVED_DARK.load(Ordering::Relaxed) {
        return;
    }
    RESOLVED_DARK.store(dark, Ordering::Relaxed);
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, Some(window), cx);
    apply_tokens(cx);
}

#[inline]
pub fn hex(value: u32) -> Hsla {
    rgba(value).into()
}

#[inline]
pub fn transparent() -> Hsla {
    hsla(0., 0., 0., 0.)
}

pub fn canvas() -> Hsla {
    hex(palette().canvas)
}

pub fn sidebar() -> Hsla {
    hex(palette().sidebar)
}

pub fn topbar() -> Hsla {
    hex(palette().topbar)
}

pub fn shell() -> Hsla {
    hex(palette().shell)
}

pub fn surface() -> Hsla {
    hex(palette().surface)
}

pub fn surface_raised() -> Hsla {
    hex(palette().surface_raised)
}

pub fn surface_hover() -> Hsla {
    hex(palette().surface_hover)
}

pub fn surface_inset() -> Hsla {
    hex(palette().surface_inset)
}

pub fn input_bg() -> Hsla {
    hex(palette().input_bg)
}

pub fn panel_stroke() -> Hsla {
    hex(palette().panel_stroke)
}

pub fn hairline() -> Hsla {
    hex(palette().hairline)
}

pub fn hairline_soft() -> Hsla {
    hex(palette().hairline_soft)
}

pub fn hairline_strong() -> Hsla {
    hex(palette().hairline_strong)
}

pub fn window_stroke() -> Hsla {
    hex(palette().window_stroke)
}

pub fn text_strong() -> Hsla {
    hex(palette().text_strong)
}

pub fn text_body() -> Hsla {
    hex(palette().text_body)
}

pub fn text_muted() -> Hsla {
    hex(palette().text_muted)
}

pub fn text_faint() -> Hsla {
    hex(palette().text_faint)
}

pub fn accent() -> Hsla {
    hex(palette().accent)
}

pub fn accent_bright() -> Hsla {
    hex(palette().accent_bright)
}

pub fn accent_ink() -> Hsla {
    hex(palette().accent_ink)
}

pub fn primary() -> Hsla {
    hex(palette().primary)
}

pub fn primary_hover() -> Hsla {
    hex(palette().primary_hover)
}

pub fn primary_active() -> Hsla {
    hex(palette().primary_active)
}

pub fn primary_ink() -> Hsla {
    hex(palette().primary_ink)
}

pub fn success() -> Hsla {
    hex(palette().success)
}

pub fn warning() -> Hsla {
    hex(palette().warning)
}

pub fn danger() -> Hsla {
    hex(palette().danger)
}

pub fn violet() -> Hsla {
    hex(palette().violet)
}

pub fn blue() -> Hsla {
    hex(palette().blue)
}

pub fn terminal_bg() -> Hsla {
    hex(palette().terminal_bg)
}

pub fn tab_hover() -> Hsla {
    hex(palette().tab_hover)
}

pub fn tab_active() -> Hsla {
    hex(palette().tab_active)
}

pub fn tab_close_hot() -> Hsla {
    hex(palette().tab_close_hot)
}

pub fn mix(from: Hsla, to: Hsla, amount: f32) -> Hsla {
    let from = from.to_rgb();
    let to = to.to_rgb();
    let amount = amount.clamp(0., 1.);
    Hsla::from(Rgba {
        r: from.r + (to.r - from.r) * amount,
        g: from.g + (to.g - from.g) * amount,
        b: from.b + (to.b - from.b) * amount,
        a: from.a + (to.a - from.a) * amount,
    })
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

/// Installs the default OrbitDesk dark tokens on top of GPUI Kit so stock
/// components (buttons, inputs, scrollbars) follow the same palette.
pub fn install(cx: &mut App) {
    apply_settings(cx, None, &AppearanceSettings::default());
}

fn apply_tokens(cx: &mut App) {
    Theme::update(cx, |theme| {
        theme.radius = px(8.);
        theme.radius_lg = px(12.);

        theme.background = canvas();
        theme.foreground = text_body();
        theme.border = hairline();
        theme.muted = surface_raised();
        theme.muted_foreground = text_muted();
        theme.popover = surface();
        theme.popover_foreground = text_strong();
        theme.overlay = if is_dark() {
            hex(0x080B10CC)
        } else {
            hex(0x17223166)
        };
        theme.selection = tab_active();
        theme.ring = if current_settings().high_contrast {
            accent()
        } else {
            text_faint()
        };

        theme.primary = primary();
        theme.primary_hover = primary_hover();
        theme.primary_active = primary_active();
        theme.primary_foreground = primary_ink();

        theme.secondary = surface();
        theme.secondary_hover = surface_raised();
        theme.secondary_active = surface_hover();
        theme.secondary_foreground = text_strong();

        theme.button = surface();
        theme.button_hover = surface_raised();
        theme.button_active = surface_hover();
        theme.button_foreground = text_strong();
        theme.button_primary = primary();
        theme.button_primary_hover = primary_hover();
        theme.button_primary_active = primary_active();
        theme.button_primary_foreground = primary_ink();
        theme.button_secondary = surface();
        theme.button_secondary_hover = surface_raised();
        theme.button_secondary_active = surface_hover();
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

        theme.input = input_bg();
        theme.colors.list = surface();
        theme.list_hover = surface_raised();
        theme.list_active = surface_hover();
        theme.list_active_border = window_stroke();
        theme.accent = surface_hover();
        theme.accent_foreground = text_strong();

        theme.success = success();
        theme.warning = warning();
        theme.danger = danger();
        theme.info = blue();
        theme.skeleton = surface_raised();
        theme.scrollbar = surface();
        theme.scrollbar_thumb = hairline();
        theme.scrollbar_thumb_hover = hairline_strong();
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

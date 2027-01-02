//! 原生终端工作区：多标签会话、滚动回看、尺寸同步与渲染。

use std::collections::{HashMap, VecDeque};
use std::io::Write as _;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use orbit_runtime::{
    MAX_RUNTIME_TRIGGER_RULES, MAX_TRIGGER_IMPORT_BYTES, parse_terminal_trigger_import,
    rule_has_dangerous_action,
};
use orbit_terminal::{
    AsciicastPlayer, OutputTriggerAction, OutputTriggerContext, OutputTriggerEngine,
    OutputTriggerEvent, OutputTriggerRule, OutputTriggerScope, export_rules_json, parse_asciicast,
    validate_trigger_rules,
};

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum TerminalSplitAxis {
    #[default]
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum TerminalThemeChoice {
    #[default]
    Orbit,
    SolarizedDark,
    Dracula,
    Nord,
    GruvboxDark,
    SolarizedLight,
    Custom,
}

impl TerminalThemeChoice {
    pub(super) const ALL: [Self; 6] = [
        Self::Orbit,
        Self::SolarizedDark,
        Self::Dracula,
        Self::Nord,
        Self::GruvboxDark,
        Self::SolarizedLight,
    ];

    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Orbit => "orbit",
            Self::SolarizedDark => "solarized-dark",
            Self::Dracula => "dracula",
            Self::Nord => "nord",
            Self::GruvboxDark => "gruvbox-dark",
            Self::SolarizedLight => "solarized-light",
            Self::Custom => "custom",
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Orbit => "Orbit 深色",
            Self::SolarizedDark => "Solarized Dark",
            Self::Dracula => "Dracula",
            Self::Nord => "Nord",
            Self::GruvboxDark => "Gruvbox Dark",
            Self::SolarizedLight => "Solarized Light",
            Self::Custom => "自定义",
        }
    }

    pub(super) fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        if value.eq_ignore_ascii_case(Self::Custom.id()) {
            return Some(Self::Custom);
        }
        Self::ALL
            .into_iter()
            .find(|theme| theme.id().eq_ignore_ascii_case(value))
    }

    pub(super) const fn palette(self) -> TerminalPalette {
        match self {
            Self::Orbit => TerminalPalette {
                background: 0x0B0E13FF,
                foreground: 0xD5DCE6FF,
                cursor: 0xE2E7EEFF,
                selection: 0x34445E99,
                ansi: [
                    0x1B2434FF, 0xFF7189FF, 0x62E29FFF, 0xF4C35AFF, 0x6CA8FFFF, 0xC39BFFFF,
                    0x4FD8E8FF, 0xD3E0F0FF, 0x5C708DFF, 0xFF9AAFFF, 0x8CF3BEFF, 0xFFD983FF,
                    0x96C1FFFF, 0xD8BCFFFF, 0x86EEF7FF, 0xF2F7FDFF,
                ],
            },
            Self::SolarizedDark => TerminalPalette {
                background: 0x002B36FF,
                foreground: 0x839496FF,
                cursor: 0x93A1A1FF,
                selection: 0x073642CC,
                ansi: [
                    0x073642FF, 0xDC322FFF, 0x859900FF, 0xB58900FF, 0x268BD2FF, 0xD33682FF,
                    0x2AA198FF, 0xEEE8D5FF, 0x002B36FF, 0xCB4B16FF, 0x586E75FF, 0x657B83FF,
                    0x839496FF, 0x6C71C4FF, 0x93A1A1FF, 0xFDF6E3FF,
                ],
            },
            Self::Dracula => TerminalPalette {
                background: 0x282A36FF,
                foreground: 0xF8F8F2FF,
                cursor: 0xF8F8F0FF,
                selection: 0x44475A99,
                ansi: [
                    0x21222CFF, 0xFF5555FF, 0x50FA7BFF, 0xF1FA8CFF, 0xBD93F9FF, 0xFF79C6FF,
                    0x8BE9FDFF, 0xF8F8F2FF, 0x6272A4FF, 0xFF6E6EFF, 0x69FF94FF, 0xFFFFA5FF,
                    0xD6ACFFFF, 0xFF92D0FF, 0xA4FFFFFF, 0xFFFFFFFF,
                ],
            },
            Self::Nord => TerminalPalette {
                background: 0x2E3440FF,
                foreground: 0xD8DEE9FF,
                cursor: 0x88C0D0FF,
                selection: 0x4C566A99,
                ansi: [
                    0x3B4252FF, 0xBF616AFF, 0xA3BE8CFF, 0xEBCB8BFF, 0x81A1C1FF, 0xB48EADFF,
                    0x88C0D0FF, 0xE5E9F0FF, 0x4C566AFF, 0xBF616AFF, 0xA3BE8CFF, 0xEBCB8BFF,
                    0x81A1C1FF, 0xB48EADFF, 0x8FBCBBFF, 0xECEFF4FF,
                ],
            },
            Self::GruvboxDark => TerminalPalette {
                background: 0x282828FF,
                foreground: 0xEBDBB2FF,
                cursor: 0xFE8019FF,
                selection: 0x665C5499,
                ansi: [
                    0x282828FF, 0xCC241DFF, 0x98971AFF, 0xD79921FF, 0x458588FF, 0xB16286FF,
                    0x689D6AFF, 0xA89984FF, 0x928374FF, 0xFB4934FF, 0xB8BB26FF, 0xFABD2FFF,
                    0x83A598FF, 0xD3869BFF, 0x8EC07CFF, 0xEBDBB2FF,
                ],
            },
            Self::SolarizedLight => TerminalPalette {
                background: 0xFDF6E3FF,
                foreground: 0x586E75FF,
                cursor: 0x073642FF,
                selection: 0xEEE8D599,
                ansi: [
                    0x073642FF, 0xDC322FFF, 0x859900FF, 0xB58900FF, 0x268BD2FF, 0xD33682FF,
                    0x2AA198FF, 0xEEE8D5FF, 0x002B36FF, 0xCB4B16FF, 0x586E75FF, 0x657B83FF,
                    0x839496FF, 0x6C71C4FF, 0x93A1A1FF, 0xFDF6E3FF,
                ],
            },
            Self::Custom => Self::Orbit.palette(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TerminalPalette {
    pub(super) background: u32,
    pub(super) foreground: u32,
    pub(super) cursor: u32,
    pub(super) selection: u32,
    pub(super) ansi: [u32; 16],
}

pub(super) const TERMINAL_CUSTOM_THEME_SETTING_KEY: &str = "ui.terminalCustomTheme";
pub(super) const TERMINAL_KEYWORDS_SETTING_KEY: &str = "ui.terminalKeywords";
pub(super) const MAX_TERMINAL_KEYWORDS: usize = 32;
pub(super) const MAX_TERMINAL_KEYWORD_CHARS: usize = 64;
const MAX_TERMINAL_KEYWORD_TOTAL_BYTES: usize = 2_048;
const MAX_TERMINAL_KEYWORD_OVERLAYS: usize = 256;
const MAX_COMMAND_SUGGESTIONS: usize = 8;
const MAX_COMMAND_QUERY_CHARS: usize = 128;

pub(super) const TERMINAL_CUSTOM_THEME_FIELD_LABELS: [&str; 20] = [
    "背景",
    "前景",
    "光标",
    "选区",
    "ANSI 0 · 黑",
    "ANSI 1 · 红",
    "ANSI 2 · 绿",
    "ANSI 3 · 黄",
    "ANSI 4 · 蓝",
    "ANSI 5 · 品红",
    "ANSI 6 · 青",
    "ANSI 7 · 白",
    "ANSI 8 · 亮黑",
    "ANSI 9 · 亮红",
    "ANSI 10 · 亮绿",
    "ANSI 11 · 亮黄",
    "ANSI 12 · 亮蓝",
    "ANSI 13 · 亮品红",
    "ANSI 14 · 亮青",
    "ANSI 15 · 亮白",
];

pub(super) const TERMINAL_KEYWORD_COLOR_CHOICES: [(&str, &str); 6] = [
    ("yellow", "警告"),
    ("red", "错误"),
    ("green", "成功"),
    ("blue", "信息"),
    ("purple", "调试"),
    ("orange", "强调"),
];

const DEFAULT_TERMINAL_KEYWORDS: [&str; 5] = ["error", "warning", "failed", "exception", "denied"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TerminalCustomTheme {
    pub(super) background: u32,
    pub(super) foreground: u32,
    pub(super) cursor: u32,
    pub(super) selection: u32,
    pub(super) ansi: [u32; 16],
}

impl TerminalCustomTheme {
    pub(super) fn from_palette(palette: TerminalPalette) -> Self {
        Self {
            background: palette.background | 0xFF,
            foreground: palette.foreground | 0xFF,
            cursor: palette.cursor | 0xFF,
            selection: palette.selection | 0xFF,
            ansi: palette.ansi.map(|color| color | 0xFF),
        }
    }

    pub(super) fn palette(self) -> TerminalPalette {
        TerminalPalette {
            background: self.background,
            foreground: self.foreground,
            cursor: self.cursor,
            selection: self.selection,
            ansi: self.ansi,
        }
    }

    fn values(self) -> [u32; 20] {
        let mut values = [0; 20];
        values[0] = self.background;
        values[1] = self.foreground;
        values[2] = self.cursor;
        values[3] = self.selection;
        values[4..].copy_from_slice(&self.ansi);
        values
    }

    fn from_values(values: [u32; 20]) -> Self {
        let mut ansi = [0; 16];
        ansi.copy_from_slice(&values[4..]);
        Self {
            background: values[0],
            foreground: values[1],
            cursor: values[2],
            selection: values[3],
            ansi,
        }
    }

    fn to_json_value(self) -> serde_json::Value {
        serde_json::json!({
            "schemaVersion": 1,
            "background": terminal_color_hex_string(self.background),
            "foreground": terminal_color_hex_string(self.foreground),
            "cursor": terminal_color_hex_string(self.cursor),
            "selection": terminal_color_hex_string(self.selection),
            "ansi": self.ansi.map(terminal_color_hex_string),
        })
    }

    fn from_json_value(value: &serde_json::Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "自定义终端配色必须为 JSON 对象".to_owned())?;
        let read_color = |key: &str, label: &str| -> Result<u32, String> {
            let raw = object
                .get(key)
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| format!("{label} 缺少 #RRGGBB 颜色"))?;
            parse_terminal_hex_color(raw).map_err(|error| format!("{label}: {error}"))
        };
        let background = read_color("background", "背景")?;
        let foreground = read_color("foreground", "前景")?;
        let cursor = read_color("cursor", "光标")?;
        let selection = read_color("selection", "选区")?;
        let ansi_values = object
            .get("ansi")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| "ANSI 配色必须为数组".to_owned())?;
        if ansi_values.len() != 16 {
            return Err("ANSI 配色必须恰好包含 16 个颜色".to_owned());
        }
        let mut ansi = [0; 16];
        for (index, raw) in ansi_values.iter().enumerate() {
            let raw = raw
                .as_str()
                .ok_or_else(|| format!("ANSI {index} 必须为 #RRGGBB 字符串"))?;
            ansi[index] =
                parse_terminal_hex_color(raw).map_err(|error| format!("ANSI {index}: {error}"))?;
        }
        Ok(Self {
            background,
            foreground,
            cursor,
            selection,
            ansi,
        })
    }
}

pub(super) fn parse_terminal_hex_color(raw: &str) -> Result<u32, &'static str> {
    let value = raw.trim();
    if value.len() != 7 || !value.starts_with('#') {
        return Err("必须为严格的 #RRGGBB 格式");
    }
    let digits = &value[1..];
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("必须为严格的 #RRGGBB 格式");
    }
    u32::from_str_radix(digits, 16)
        .map(|rgb| (rgb << 8) | 0xFF)
        .map_err(|_| "必须为严格的 #RRGGBB 格式")
}

pub(super) fn terminal_color_hex_string(color: u32) -> String {
    format!("#{:06X}", color >> 8)
}

pub(super) struct TerminalCustomThemeEditor {
    pub(super) fields: [Entity<InputState>; 20],
    previous_focus: Option<FocusHandle>,
}

pub(super) struct TerminalKeywordEditor {
    pub(super) input: Entity<TextareaState>,
    pub(super) color: String,
    previous_focus: Option<FocusHandle>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TerminalKeywordHighlights {
    pub(super) color: String,
    pub(super) keywords: Vec<String>,
}

impl Default for TerminalKeywordHighlights {
    fn default() -> Self {
        Self {
            color: "yellow".to_owned(),
            keywords: DEFAULT_TERMINAL_KEYWORDS
                .into_iter()
                .map(str::to_owned)
                .collect(),
        }
    }
}

impl TerminalKeywordHighlights {
    fn to_json_value(&self) -> serde_json::Value {
        serde_json::json!({
            "schemaVersion": 1,
            "color": self.color,
            "keywords": self.keywords,
        })
    }

    fn from_json_value(value: &serde_json::Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "关键词高亮配置必须为 JSON 对象".to_owned())?;
        let color = object
            .get("color")
            .and_then(serde_json::Value::as_str)
            .and_then(normalize_terminal_keyword_color)
            .unwrap_or("yellow")
            .to_owned();
        let keywords = object
            .get("keywords")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| "关键词列表必须为数组".to_owned())?
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "关键词必须为字符串".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let keywords = validate_terminal_keyword_list(keywords)?;
        Ok(Self { color, keywords })
    }
}

pub(super) fn normalize_terminal_keyword_color(value: &str) -> Option<&'static str> {
    let value = value.trim().to_ascii_lowercase();
    TERMINAL_KEYWORD_COLOR_CHOICES
        .into_iter()
        .find(|(key, _)| *key == value)
        .map(|(key, _)| key)
}

pub(super) fn parse_terminal_keyword_lines(raw: &str) -> Result<Vec<String>, String> {
    let keywords = raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    validate_terminal_keyword_list(keywords)
}

fn validate_terminal_keyword_list(keywords: Vec<String>) -> Result<Vec<String>, String> {
    let mut normalized = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut total_bytes = 0usize;
    for raw in keywords {
        let keyword = raw.trim().to_owned();
        if keyword.is_empty() {
            continue;
        }
        if keyword.chars().count() > MAX_TERMINAL_KEYWORD_CHARS {
            return Err(format!(
                "单个关键词最多 {MAX_TERMINAL_KEYWORD_CHARS} 个字符"
            ));
        }
        if keyword.chars().any(char::is_control) {
            return Err("关键词不能包含控制字符".to_owned());
        }
        total_bytes = total_bytes.saturating_add(keyword.len());
        if total_bytes > MAX_TERMINAL_KEYWORD_TOTAL_BYTES {
            return Err(format!(
                "关键词总长度最多 {MAX_TERMINAL_KEYWORD_TOTAL_BYTES} 字节"
            ));
        }
        let folded = terminal_ascii_fold(&keyword);
        if seen.insert(folded) {
            normalized.push(keyword);
            if normalized.len() > MAX_TERMINAL_KEYWORDS {
                return Err(format!("最多允许 {MAX_TERMINAL_KEYWORDS} 个关键词"));
            }
        }
    }
    Ok(normalized)
}

fn terminal_ascii_fold(value: &str) -> String {
    value.chars().map(|c| c.to_ascii_lowercase()).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalCommandMatchKind {
    Exact,
    WordBoundary,
    Initials,
    Subsequence,
}

impl TerminalCommandMatchKind {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Exact => "匹配",
            Self::WordBoundary => "词边界",
            Self::Initials => "首字母",
            Self::Subsequence => "子序列",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TerminalCommandSuggestion {
    pub(super) block_id: u64,
    pub(super) command: String,
    pub(super) cwd: Option<String>,
    pub(super) status: CommandBlockStatus,
    pub(super) started_at_ms: i64,
    pub(super) match_kind: TerminalCommandMatchKind,
    pub(super) score: i32,
    recency: usize,
}

pub(super) struct TerminalCommandSuggestionUi {
    pub(super) input: Entity<InputState>,
    _subscription: Subscription,
    pub(super) selected: usize,
    pub(super) notice: Option<String>,
}

pub(super) struct TerminalRecording {
    pub(super) path: std::path::PathBuf,
    pub(super) cast_path: std::path::PathBuf,
    file: std::fs::File,
    cast_file: std::fs::File,
    started: Instant,
    pub(super) bytes_written: u64,
    pub(super) cast_events: u64,
}

const TERMINAL_REPLAY_SPEEDS: [f64; 4] = [0.5, 1.0, 2.0, 4.0];

impl std::fmt::Debug for TerminalRecording {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TerminalRecording")
            .field("path", &self.path)
            .field("cast_path", &self.cast_path)
            .field("bytes_written", &self.bytes_written)
            .field("cast_events", &self.cast_events)
            .finish()
    }
}

#[derive(Debug, Clone)]
struct TerminalTabDrag {
    tab_id: u64,
    label: String,
}

struct TerminalTabDragPreview {
    label: String,
}

impl Render for TerminalTabDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .h(px(26.))
            .max_w(px(240.))
            .px(px(9.))
            .items_center()
            .gap(px(7.))
            .rounded(px(7.))
            .bg(theme::surface_raised())
            .border_1()
            .border_color(theme::accent().opacity(0.45))
            .text_size(px(12.))
            .text_color(theme::text_strong())
            .child(theme::icon(IconName::SquareTerminal, 12., theme::accent()))
            .child(
                div()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(self.label.clone()),
            )
    }
}

#[derive(Debug, Default)]
pub(super) struct TerminalImeState {
    pub(super) tab_id: Option<u64>,
    pub(super) text: String,
    pub(super) cursor_utf16: usize,
}

pub(super) struct TerminalLayoutState {
    pub(super) split_axis: TerminalSplitAxis,
    pub(super) split_tabs: Vec<u64>,
    pub(super) broadcast_input: bool,
    pub(super) tabbar_vertical: bool,
    pub(super) tabbar_collapsed: bool,
    pub(super) theme: TerminalThemeChoice,
    pub(super) persisted_theme: TerminalThemeChoice,
    pub(super) custom_theme: Option<TerminalCustomTheme>,
    pub(super) persisted_custom_theme: Option<TerminalCustomTheme>,
    pub(super) custom_theme_preview: bool,
    pub(super) custom_theme_editor: Option<TerminalCustomThemeEditor>,
    pub(super) custom_theme_error: Option<String>,
    pub(super) custom_theme_notice: Option<String>,
    pub(super) keyword_highlights: TerminalKeywordHighlights,
    pub(super) persisted_keyword_highlights: TerminalKeywordHighlights,
    pub(super) keyword_editor: Option<TerminalKeywordEditor>,
    pub(super) keyword_editor_error: Option<String>,
    pub(super) keyword_editor_notice: Option<String>,
    pub(super) command_suggestions: HashMap<u64, TerminalCommandSuggestionUi>,
    pub(super) recordings: HashMap<u64, TerminalRecording>,
    pub(super) ime: TerminalImeState,
    pub(super) image_cache: std::cell::RefCell<HashMap<(u64, u64), Arc<gpui::Image>>>,
    pub(super) replay: Option<TerminalReplayUi>,
    pub(super) last_cast_path: Option<std::path::PathBuf>,
    pub(super) context_menu: Option<TerminalContextMenu>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TerminalContextMenu {
    pub(super) tab_id: u64,
    pub(super) x: f32,
    pub(super) y: f32,
}

pub(super) struct TerminalReplayUi {
    pub(super) path_input: Entity<InputState>,
    pub(super) player: Option<AsciicastPlayer>,
    pub(super) title: Option<String>,
    pub(super) error: Option<String>,
    pub(super) playing: bool,
    pub(super) speed_index: usize,
    pub(super) generation: u64,
}

impl Default for TerminalLayoutState {
    fn default() -> Self {
        Self {
            split_axis: TerminalSplitAxis::Horizontal,
            split_tabs: Vec::new(),
            broadcast_input: false,
            tabbar_vertical: false,
            tabbar_collapsed: false,
            theme: TerminalThemeChoice::Orbit,
            persisted_theme: TerminalThemeChoice::Orbit,
            custom_theme: None,
            persisted_custom_theme: None,
            custom_theme_preview: false,
            custom_theme_editor: None,
            custom_theme_error: None,
            custom_theme_notice: None,
            keyword_highlights: TerminalKeywordHighlights::default(),
            persisted_keyword_highlights: TerminalKeywordHighlights::default(),
            keyword_editor: None,
            keyword_editor_error: None,
            keyword_editor_notice: None,
            command_suggestions: HashMap::new(),
            recordings: HashMap::new(),
            ime: TerminalImeState::default(),
            image_cache: std::cell::RefCell::new(HashMap::new()),
            replay: None,
            last_cast_path: None,
            context_menu: None,
        }
    }
}

impl TerminalLayoutState {
    pub(super) fn active_palette(&self) -> TerminalPalette {
        if self.theme == TerminalThemeChoice::Custom {
            self.custom_theme
                .map(TerminalCustomTheme::palette)
                .unwrap_or_else(|| TerminalThemeChoice::Orbit.palette())
        } else {
            self.theme.palette()
        }
    }
}

impl LiveTerminal {
    pub(super) fn dom_key(&self) -> String {
        match self.kind {
            TerminalKind::Ssh => self.node_id.clone(),
            TerminalKind::Telnet => format!("telnet-{}", self.id),
            TerminalKind::Local => format!("local-{}", self.id),
        }
    }

    fn protocol(&self) -> MachineProtocol {
        match self.kind {
            TerminalKind::Ssh => MachineProtocol::Ssh,
            TerminalKind::Telnet => MachineProtocol::Telnet,
            TerminalKind::Local => MachineProtocol::Ssh,
        }
    }

    pub(super) fn send_input(&self, data: Vec<u8>) -> bool {
        if let Some(session) = self.local_session.as_ref() {
            session.send_input(data)
        } else if let Some(session) = self.telnet_session.as_ref() {
            session.send_input(data)
        } else if let Some(session) = self.session.as_ref() {
            session.send_input(data)
        } else {
            false
        }
    }

    fn resize_session(&self, cols: u16, rows: u16) -> bool {
        if let Some(session) = self.local_session.as_ref() {
            session.resize(cols, rows)
        } else if let Some(session) = self.telnet_session.as_ref() {
            session.resize(cols, rows)
        } else if let Some(session) = self.session.as_ref() {
            session.resize(cols, rows)
        } else {
            false
        }
    }

    pub(super) fn close_sessions(&mut self) {
        self.auth_prompt = None;
        if let Some(session) = self.session.take() {
            session.close();
        }
        if let Some(session) = self.telnet_session.take() {
            session.close();
        }
        if let Some(session) = self.local_session.take() {
            session.close();
        }
    }

    fn drain_events(&self) -> Vec<TerminalSessionEvent> {
        if let Some(session) = self.local_session.as_ref() {
            session.drain()
        } else if let Some(session) = self.telnet_session.as_ref() {
            session
                .drain()
                .into_iter()
                .map(|event| match event {
                    TelnetSessionEvent::Connected => TerminalSessionEvent::Connected,
                    TelnetSessionEvent::Data(data) => TerminalSessionEvent::Data(data),
                    TelnetSessionEvent::Exited(code) => TerminalSessionEvent::Exited(code),
                    TelnetSessionEvent::Closed => TerminalSessionEvent::Closed,
                    TelnetSessionEvent::Error(message) => TerminalSessionEvent::Error(message),
                })
                .collect()
        } else if let Some(session) = self.session.as_ref() {
            session.drain()
        } else {
            Vec::new()
        }
    }

    fn sessions_closed(&self) -> bool {
        if let Some(session) = self.local_session.as_ref() {
            session.is_closed()
        } else if let Some(session) = self.telnet_session.as_ref() {
            session.is_closed()
        } else if let Some(session) = self.session.as_ref() {
            session.is_closed()
        } else {
            false
        }
    }

    fn history_paused(&self) -> bool {
        self.emulator.history_paused()
    }
}

impl OrbitShell {
    pub(super) fn zoom_terminal_font(
        &mut self,
        delta: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = (self.terminal_font_size + delta).clamp(9.0, 20.0);
        if (next - self.terminal_font_size).abs() < f32::EPSILON {
            return;
        }
        self.terminal_font_size = next;
        self.sync_terminal_sizes(window, cx);
        self.persist_terminal_font_size();
        self.model.activity = format!("终端字号 {next:.0}px");
        cx.notify();
    }

    fn persist_terminal_font_size(&self) {
        if let Some(runtime) = self.open_runtime() {
            let size = f64::from(self.terminal_font_size);
            let _ = runtime.update_settings_blocking(move |settings| {
                settings
                    .extra
                    .insert("ui.terminalFontSize".to_owned(), serde_json::json!(size));
            });
        }
    }

    pub(super) fn persist_terminal_layout(&self) {
        if let Some(runtime) = self.open_runtime() {
            let broadcast = self.terminal_layout.broadcast_input;
            let vertical = self.terminal_layout.tabbar_vertical;
            let collapsed = self.terminal_layout.tabbar_collapsed;
            let theme = self.terminal_layout.persisted_theme.id().to_owned();
            let custom_theme = self
                .terminal_layout
                .persisted_custom_theme
                .map(TerminalCustomTheme::to_json_value);
            let keywords = self
                .terminal_layout
                .persisted_keyword_highlights
                .to_json_value();
            let _ = runtime.update_settings_blocking(move |settings| {
                settings.extra.insert(
                    "ui.terminalBroadcast".to_owned(),
                    serde_json::json!(broadcast),
                );
                settings.extra.insert(
                    "ui.terminalTabbarVertical".to_owned(),
                    serde_json::json!(vertical),
                );
                settings.extra.insert(
                    "ui.terminalTabbarCollapsed".to_owned(),
                    serde_json::json!(collapsed),
                );
                settings
                    .extra
                    .insert("ui.terminalTheme".to_owned(), serde_json::json!(theme));
                match custom_theme {
                    Some(value) => {
                        settings
                            .extra
                            .insert(TERMINAL_CUSTOM_THEME_SETTING_KEY.to_owned(), value);
                    }
                    None => {
                        settings.extra.remove(TERMINAL_CUSTOM_THEME_SETTING_KEY);
                    }
                }
                settings
                    .extra
                    .insert(TERMINAL_KEYWORDS_SETTING_KEY.to_owned(), keywords);
            });
        }
    }

    fn clear_terminal_ime(&mut self) {
        self.terminal_layout.ime = TerminalImeState::default();
    }

    fn terminal_image_source(
        &self,
        tab_id: u64,
        image: &orbit_terminal::TerminalImage,
    ) -> Arc<gpui::Image> {
        let key = (tab_id, image.id);
        if let Some(cached) = self.terminal_layout.image_cache.borrow().get(&key).cloned() {
            return cached;
        }
        let format = match image.format {
            orbit_terminal::TerminalImageFormat::Png => gpui::ImageFormat::Png,
            orbit_terminal::TerminalImageFormat::Jpeg => gpui::ImageFormat::Jpeg,
            orbit_terminal::TerminalImageFormat::Gif => gpui::ImageFormat::Gif,
            orbit_terminal::TerminalImageFormat::WebP => gpui::ImageFormat::Webp,
        };
        let source = Arc::new(gpui::Image::from_bytes(format, image.bytes.to_vec()));
        let mut cache = self.terminal_layout.image_cache.borrow_mut();
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(key, source.clone());
        source
    }

    fn clear_terminal_images_for_tab(&self, tab_id: u64) {
        self.terminal_layout
            .image_cache
            .borrow_mut()
            .retain(|(cached_tab, _), _| *cached_tab != tab_id);
    }

    fn send_terminal_paste_text(&mut self, tab_id: u64, text: &str) -> bool {
        let Some(live) = self.terminal_tabs.iter().find(|tab| tab.id == tab_id) else {
            return false;
        };
        let bracketed_paste = live.snapshot.bracketed_paste;
        let mut payload = text.replace("\r\n", "\r").replace('\n', "\r");
        if bracketed_paste {
            payload = format!("\x1b[200~{payload}\x1b[201~");
        }
        self.send_terminal_input(tab_id, payload.into_bytes());
        true
    }

    fn commit_terminal_ime_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.clear_terminal_ime();
        if !text.is_empty()
            && let Some(tab_id) = self.active_terminal
            && self.terminal_tabs.iter().any(|tab| {
                tab.id == tab_id
                    && tab.auth_prompt.is_none()
                    && matches!(
                        tab.status,
                        TerminalStatus::Connected | TerminalStatus::Connecting
                    )
            })
        {
            self.send_terminal_input(tab_id, text.as_bytes().to_vec());
        }
        cx.notify();
    }

    fn terminal_valid_pane_ids(&self) -> Vec<u64> {
        self.terminal_layout
            .split_tabs
            .iter()
            .copied()
            .filter(|tab_id| self.terminal_tabs.iter().any(|tab| tab.id == *tab_id))
            .take(4)
            .collect()
    }

    fn activate_terminal_tab(&mut self, tab_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(focus) = self
            .terminal_tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| tab.focus.clone())
        else {
            return;
        };
        self.clear_terminal_ime();
        if self.terminal_layout.split_tabs.len() > 1 {
            if self.terminal_layout.split_tabs.contains(&tab_id) {
                self.active_terminal = Some(tab_id);
            } else if let Some(position) = self.active_terminal.and_then(|active| {
                self.terminal_layout
                    .split_tabs
                    .iter()
                    .position(|id| *id == active)
            }) {
                self.terminal_layout.split_tabs[position] = tab_id;
                self.active_terminal = Some(tab_id);
            } else if self.terminal_layout.split_tabs.len() < 4 {
                self.terminal_layout.split_tabs.push(tab_id);
                self.active_terminal = Some(tab_id);
            } else {
                self.active_terminal = Some(tab_id);
            }
        } else {
            self.terminal_layout.split_tabs.clear();
            self.active_terminal = Some(tab_id);
        }
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn split_terminal(
        &mut self,
        axis: TerminalSplitAxis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_terminal_ime();
        let Some(active) = self.active_terminal else {
            self.model.activity = "请先打开一个终端会话再分屏".to_owned();
            cx.notify();
            return;
        };
        if !self.terminal_tabs.iter().any(|tab| tab.id == active) {
            return;
        }
        let previous_axis = self.terminal_layout.split_axis;
        self.terminal_layout.split_axis = axis;
        self.terminal_layout
            .split_tabs
            .retain(|tab_id| self.terminal_tabs.iter().any(|tab| tab.id == *tab_id));
        if self.terminal_layout.split_tabs.len() > 1 {
            if previous_axis == axis {
                self.add_terminal_split_pane(active, window, cx);
            } else {
                self.model.activity = match axis {
                    TerminalSplitAxis::Horizontal => "已切换为左右分屏".to_owned(),
                    TerminalSplitAxis::Vertical => "已切换为上下分屏".to_owned(),
                };
                cx.notify();
            }
            return;
        }
        if !self.terminal_layout.split_tabs.contains(&active) {
            self.terminal_layout.split_tabs.push(active);
        }
        if self.terminal_layout.split_tabs.len() >= 4 {
            self.model.activity = "终端最多支持 4 个分屏窗格".to_owned();
            cx.notify();
            return;
        }
        if let Some((other_id, focus)) = self
            .terminal_tabs
            .iter()
            .find(|tab| !self.terminal_layout.split_tabs.contains(&tab.id))
            .map(|tab| (tab.id, tab.focus.clone()))
        {
            self.terminal_layout.split_tabs.push(other_id);
            self.active_terminal = Some(other_id);
            window.focus(&focus, cx);
            self.model.activity = match axis {
                TerminalSplitAxis::Horizontal => "已切换为左右分屏".to_owned(),
                TerminalSplitAxis::Vertical => "已切换为上下分屏".to_owned(),
            };
            cx.notify();
            return;
        }
        let previous_tabs = self
            .terminal_tabs
            .iter()
            .map(|tab| tab.id)
            .collect::<Vec<_>>();
        self.open_local_terminal(window, cx);
        let Some(new_id) = self
            .active_terminal
            .filter(|tab_id| !previous_tabs.contains(tab_id))
        else {
            self.active_terminal = Some(active);
            return;
        };
        if !self.terminal_layout.split_tabs.contains(&active) {
            self.terminal_layout.split_tabs.push(active);
        }
        if !self.terminal_layout.split_tabs.contains(&new_id) {
            self.terminal_layout.split_tabs.push(new_id);
        }
        self.model.activity = match axis {
            TerminalSplitAxis::Horizontal => "已新建本地终端并进入左右分屏".to_owned(),
            TerminalSplitAxis::Vertical => "已新建本地终端并进入上下分屏".to_owned(),
        };
        cx.notify();
    }

    fn add_terminal_split_pane(
        &mut self,
        active: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_terminal_ime();
        let mut unique = Vec::new();
        for tab_id in self.terminal_layout.split_tabs.drain(..) {
            if self.terminal_tabs.iter().any(|tab| tab.id == tab_id) && !unique.contains(&tab_id) {
                unique.push(tab_id);
            }
        }
        self.terminal_layout.split_tabs = unique;
        if self.terminal_layout.split_tabs.len() >= 4 {
            self.model.activity = "终端最多支持 4 个分屏窗格".to_owned();
            cx.notify();
            return;
        }
        if !self.terminal_layout.split_tabs.contains(&active) {
            self.terminal_layout.split_tabs.push(active);
        }
        if let Some((other_id, focus)) = self
            .terminal_tabs
            .iter()
            .find(|tab| !self.terminal_layout.split_tabs.contains(&tab.id))
            .map(|tab| (tab.id, tab.focus.clone()))
        {
            self.terminal_layout.split_tabs.push(other_id);
            self.active_terminal = Some(other_id);
            window.focus(&focus, cx);
            self.model.activity = match self.terminal_layout.split_axis {
                TerminalSplitAxis::Horizontal => "已添加左右分屏窗格".to_owned(),
                TerminalSplitAxis::Vertical => "已添加上下分屏窗格".to_owned(),
            };
            cx.notify();
            return;
        }
        let previous_tabs = self
            .terminal_tabs
            .iter()
            .map(|tab| tab.id)
            .collect::<Vec<_>>();
        self.open_local_terminal(window, cx);
        let Some(new_id) = self
            .active_terminal
            .filter(|tab_id| !previous_tabs.contains(tab_id))
        else {
            self.active_terminal = Some(active);
            return;
        };
        self.terminal_layout.split_tabs.push(new_id);
        self.model.activity = match self.terminal_layout.split_axis {
            TerminalSplitAxis::Horizontal => "已新建本地终端并添加左右分屏窗格".to_owned(),
            TerminalSplitAxis::Vertical => "已新建本地终端并添加上下分屏窗格".to_owned(),
        };
        cx.notify();
    }

    pub(super) fn close_terminal_split(&mut self, cx: &mut Context<Self>) {
        self.terminal_layout.split_tabs.clear();
        if self
            .active_terminal
            .is_none_or(|tab_id| !self.terminal_tabs.iter().any(|tab| tab.id == tab_id))
        {
            self.active_terminal = self.terminal_tabs.first().map(|tab| tab.id);
        }
        self.model.activity = "已退出终端分屏".to_owned();
        cx.notify();
    }

    pub(super) fn detach_terminal_pane(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(name) = self
            .terminal_tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| tab.node_name.clone())
        else {
            return;
        };
        if self.terminal_layout.ime.tab_id.is_some() {
            self.clear_terminal_ime();
        }
        self.terminal_layout.split_tabs.retain(|id| *id != tab_id);
        if self.terminal_layout.split_tabs.len() <= 1 {
            self.terminal_layout.split_tabs.clear();
        }
        self.active_terminal = self
            .terminal_layout
            .split_tabs
            .first()
            .copied()
            .or(Some(tab_id));
        self.model.activity = format!("已将 {name} 移出分屏，会话保持运行");
        cx.notify();
    }

    pub(super) fn toggle_terminal_broadcast(&mut self, cx: &mut Context<Self>) {
        self.terminal_layout.broadcast_input = !self.terminal_layout.broadcast_input;
        self.persist_terminal_layout();
        self.model.activity = if self.terminal_layout.broadcast_input {
            if self.terminal_layout.split_tabs.len() > 1 {
                "广播输入已开启：键入与粘贴将发送到当前所有分屏".to_owned()
            } else {
                "广播输入已开启；进入分屏后同步发送到所有窗格".to_owned()
            }
        } else {
            "广播输入已关闭".to_owned()
        };
        cx.notify();
    }

    pub(super) fn toggle_terminal_tabbar_vertical(&mut self, cx: &mut Context<Self>) {
        self.terminal_layout.tabbar_vertical = !self.terminal_layout.tabbar_vertical;
        if !self.terminal_layout.tabbar_vertical {
            self.terminal_layout.tabbar_collapsed = false;
        }
        self.persist_terminal_layout();
        self.model.activity = if self.terminal_layout.tabbar_vertical {
            "已切换为垂直标签栏".to_owned()
        } else {
            "已切换为水平标签栏".to_owned()
        };
        cx.notify();
    }

    pub(super) fn toggle_terminal_tabbar_collapsed(&mut self, cx: &mut Context<Self>) {
        if !self.terminal_layout.tabbar_vertical {
            return;
        }
        self.terminal_layout.tabbar_collapsed = !self.terminal_layout.tabbar_collapsed;
        self.persist_terminal_layout();
        cx.notify();
    }

    pub(super) fn set_terminal_theme(
        &mut self,
        theme: TerminalThemeChoice,
        cx: &mut Context<Self>,
    ) {
        if theme == TerminalThemeChoice::Custom {
            let Some(custom) = self.terminal_layout.persisted_custom_theme else {
                self.model.activity = "尚未保存自定义终端配色".to_owned();
                cx.notify();
                return;
            };
            if self.terminal_layout.theme == TerminalThemeChoice::Custom
                && !self.terminal_layout.custom_theme_preview
            {
                return;
            }
            self.terminal_layout.theme = TerminalThemeChoice::Custom;
            self.terminal_layout.persisted_theme = TerminalThemeChoice::Custom;
            self.terminal_layout.custom_theme = Some(custom);
            self.terminal_layout.custom_theme_preview = false;
            self.persist_terminal_layout();
            self.model.activity = "终端配色：自定义".to_owned();
            cx.notify();
            return;
        }
        if self.terminal_layout.theme == theme && !self.terminal_layout.custom_theme_preview {
            return;
        }
        self.terminal_layout.theme = theme;
        self.terminal_layout.persisted_theme = theme;
        self.terminal_layout.custom_theme = self.terminal_layout.persisted_custom_theme;
        self.terminal_layout.custom_theme_preview = false;
        self.persist_terminal_layout();
        self.model.activity = format!("终端配色：{}", theme.label());
        cx.notify();
    }

    pub(super) fn open_terminal_custom_theme_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal_layout.custom_theme_editor.is_some() {
            return;
        }
        if self.terminal_layout.keyword_editor.is_some() {
            self.close_terminal_keyword_editor(window, cx);
        }
        let source = self
            .terminal_layout
            .custom_theme
            .or(self.terminal_layout.persisted_custom_theme)
            .unwrap_or_else(|| {
                TerminalCustomTheme::from_palette(self.terminal_layout.active_palette())
            });
        let fields = std::array::from_fn(|_| {
            cx.new(|cx| InputState::new(window, cx).placeholder("#RRGGBB"))
        });
        write_terminal_custom_theme_fields(&fields, source, window, cx);
        let previous_focus = window.focused(cx);
        fields[0].update(cx, |state, cx| state.focus(window, cx));
        self.terminal_layout.custom_theme_editor = Some(TerminalCustomThemeEditor {
            fields,
            previous_focus,
        });
        self.terminal_layout.custom_theme_error = None;
        self.terminal_layout.custom_theme_notice = None;
        cx.notify();
    }

    pub(super) fn close_terminal_custom_theme_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.terminal_layout.custom_theme_editor.take() else {
            return;
        };
        if self.terminal_layout.custom_theme_preview {
            self.terminal_layout.theme = self.terminal_layout.persisted_theme;
            self.terminal_layout.custom_theme = self.terminal_layout.persisted_custom_theme;
            self.terminal_layout.custom_theme_preview = false;
        }
        self.terminal_layout.custom_theme_error = None;
        self.terminal_layout.custom_theme_notice = None;
        if let Some(focus) = editor.previous_focus.or_else(|| self.shell_focus.clone()) {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub(super) fn preview_terminal_custom_theme(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.terminal_layout.custom_theme_editor.as_ref() else {
            return;
        };
        let fields = editor.fields.clone();
        match read_terminal_custom_theme_fields(&fields, cx) {
            Ok(theme) => {
                self.terminal_layout.custom_theme = Some(theme);
                self.terminal_layout.theme = TerminalThemeChoice::Custom;
                self.terminal_layout.custom_theme_preview = true;
                self.terminal_layout.custom_theme_error = None;
                self.terminal_layout.custom_theme_notice =
                    Some("预览中：尚未写入工作区；关闭编辑器会恢复已保存配色".to_owned());
                self.model.activity = "正在预览自定义终端配色（未保存）".to_owned();
            }
            Err(error) => {
                self.terminal_layout.custom_theme_error = Some(error);
                self.terminal_layout.custom_theme_notice = None;
            }
        }
        cx.notify();
    }

    pub(super) fn apply_terminal_custom_theme(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.terminal_layout.custom_theme_editor.as_ref() else {
            return;
        };
        let fields = editor.fields.clone();
        match read_terminal_custom_theme_fields(&fields, cx) {
            Ok(theme) => {
                self.terminal_layout.custom_theme = Some(theme);
                self.terminal_layout.persisted_custom_theme = Some(theme);
                self.terminal_layout.theme = TerminalThemeChoice::Custom;
                self.terminal_layout.persisted_theme = TerminalThemeChoice::Custom;
                self.terminal_layout.custom_theme_preview = false;
                self.terminal_layout.custom_theme_error = None;
                self.terminal_layout.custom_theme_notice =
                    Some("自定义终端配色已应用并保存".to_owned());
                self.persist_terminal_layout();
                self.model.activity = "终端配色：自定义（已保存）".to_owned();
            }
            Err(error) => {
                self.terminal_layout.custom_theme_error = Some(error);
                self.terminal_layout.custom_theme_notice = None;
            }
        }
        cx.notify();
    }

    pub(super) fn reset_terminal_custom_theme(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let default_theme = TerminalCustomTheme::from_palette(TerminalThemeChoice::Orbit.palette());
        if let Some(editor) = self.terminal_layout.custom_theme_editor.as_ref() {
            write_terminal_custom_theme_fields(&editor.fields, default_theme, window, cx);
        }
        self.terminal_layout.theme = TerminalThemeChoice::Orbit;
        self.terminal_layout.persisted_theme = TerminalThemeChoice::Orbit;
        self.terminal_layout.custom_theme = None;
        self.terminal_layout.persisted_custom_theme = None;
        self.terminal_layout.custom_theme_preview = false;
        self.terminal_layout.custom_theme_error = None;
        self.terminal_layout.custom_theme_notice =
            Some("已恢复 Orbit 默认配色并清除自定义配色".to_owned());
        self.persist_terminal_layout();
        self.model.activity = "终端配色：Orbit 深色（默认）".to_owned();
        cx.notify();
    }

    pub(super) fn open_terminal_keyword_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal_layout.keyword_editor.is_some() {
            return;
        }
        if self.terminal_layout.custom_theme_editor.is_some() {
            self.close_terminal_custom_theme_editor(window, cx);
        }
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("每行一个关键词，例如 error\nwarning")
                .rows(8)
        });
        let previous_focus = window.focused(cx);
        let initial_keywords = self.terminal_layout.keyword_highlights.keywords.join("\n");
        let initial_color = self.terminal_layout.keyword_highlights.color.clone();
        input.update(cx, |state, cx| {
            state.set_value(initial_keywords, window, cx);
            state.focus(window, cx);
        });
        self.terminal_layout.keyword_editor = Some(TerminalKeywordEditor {
            input,
            color: initial_color,
            previous_focus,
        });
        self.terminal_layout.keyword_editor_error = None;
        self.terminal_layout.keyword_editor_notice = None;
        cx.notify();
    }

    pub(super) fn close_terminal_keyword_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.terminal_layout.keyword_editor.take() else {
            return;
        };
        self.terminal_layout.keyword_editor_error = None;
        self.terminal_layout.keyword_editor_notice = None;
        if let Some(focus) = editor.previous_focus.or_else(|| self.shell_focus.clone()) {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub(super) fn set_terminal_keyword_color(&mut self, color: &str, cx: &mut Context<Self>) {
        let Some(color) = normalize_terminal_keyword_color(color) else {
            return;
        };
        let Some(editor) = self.terminal_layout.keyword_editor.as_mut() else {
            return;
        };
        editor.color = color.to_owned();
        self.terminal_layout.keyword_editor_error = None;
        self.terminal_layout.keyword_editor_notice = None;
        cx.notify();
    }

    pub(super) fn apply_terminal_keywords(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.terminal_layout.keyword_editor.as_ref() else {
            return;
        };
        let input = editor.input.clone();
        let raw = editor.input.read(cx).value().to_string();
        let color = normalize_terminal_keyword_color(&editor.color)
            .unwrap_or("yellow")
            .to_owned();
        match parse_terminal_keyword_lines(&raw) {
            Ok(keywords) => {
                let normalized = TerminalKeywordHighlights { color, keywords };
                input.update(cx, |state, cx| {
                    state.set_value(normalized.keywords.join("\n"), window, cx);
                });
                self.terminal_layout.keyword_highlights = normalized.clone();
                self.terminal_layout.persisted_keyword_highlights = normalized;
                self.terminal_layout.keyword_editor_error = None;
                let count = self.terminal_layout.keyword_highlights.keywords.len();
                self.terminal_layout.keyword_editor_notice =
                    Some(format!("已应用并保存 {count} 个关键词高亮规则"));
                self.persist_terminal_layout();
                self.model.activity = format!("终端关键词高亮已更新（{count} 条）");
            }
            Err(error) => {
                self.terminal_layout.keyword_editor_error = Some(error);
                self.terminal_layout.keyword_editor_notice = None;
            }
        }
        cx.notify();
    }

    pub(super) fn reset_terminal_keywords(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let defaults = TerminalKeywordHighlights::default();
        if let Some(editor) = self.terminal_layout.keyword_editor.as_mut() {
            editor.color = defaults.color.clone();
            editor.input.update(cx, |state, cx| {
                state.set_value(defaults.keywords.join("\n"), window, cx);
            });
        }
        self.terminal_layout.keyword_highlights = defaults.clone();
        self.terminal_layout.persisted_keyword_highlights = defaults;
        self.terminal_layout.keyword_editor_error = None;
        self.terminal_layout.keyword_editor_notice = Some("已恢复默认关键词与高亮颜色".to_owned());
        self.persist_terminal_layout();
        self.model.activity = "终端关键词高亮已恢复默认".to_owned();
        cx.notify();
    }

    pub(super) fn terminal_custom_theme_editor_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(editor) = self.terminal_layout.custom_theme_editor.as_ref() else {
            return div().into_any_element();
        };
        let state_label = if self.terminal_layout.custom_theme_preview {
            "预览中（未保存）"
        } else if self.terminal_layout.theme == TerminalThemeChoice::Custom {
            "使用中（已保存）"
        } else {
            "未启用"
        };
        let state_tone = if self.terminal_layout.custom_theme_preview {
            theme::warning()
        } else if self.terminal_layout.theme == TerminalThemeChoice::Custom {
            theme::success()
        } else {
            theme::text_muted()
        };
        let fields = editor
            .fields
            .iter()
            .enumerate()
            .map(|(index, field)| {
                let raw = field.read(cx).value().trim().to_owned();
                let swatch = parse_terminal_hex_color(&raw)
                    .map(theme::hex)
                    .unwrap_or_else(|_| theme::danger());
                v_flex()
                    .w(px(156.))
                    .flex_shrink_0()
                    .gap(px(4.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                div()
                                    .size(px(10.))
                                    .flex_shrink_0()
                                    .rounded(px(3.))
                                    .bg(swatch)
                                    .border_1()
                                    .border_color(theme::hairline()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_muted())
                                    .child(TERMINAL_CUSTOM_THEME_FIELD_LABELS[index]),
                            ),
                    )
                    .child(
                        Input::new(field)
                            .id(format!("settings-terminal-custom-color-{index}"))
                            .w_full(),
                    )
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        div()
            .id("settings-terminal-custom-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(if theme::is_dark() {
                theme::hex(0x05080CE0)
            } else {
                theme::hex(0x17223166)
            })
            .child(
                v_flex()
                    .id("settings-terminal-custom-dialog")
                    .w(px(720.))
                    .max_h(px(720.))
                    .overflow_hidden()
                    .rounded(px(13.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .shadow_lg()
                    .test_support()
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(10.))
                            .px(px(18.))
                            .py(px(13.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(
                                IconName::Palette,
                                theme::violet(),
                                34.,
                            ))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child("自定义终端配色"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child("所有颜色必须为严格的 #RRGGBB；预览不会写入工作区，应用后才持久化。"),
                                    ),
                            )
                            .child(
                                div()
                                    .px(px(7.))
                                    .py(px(3.))
                                    .rounded(px(999.))
                                    .bg(state_tone.opacity(0.12))
                                    .text_size(px(9.5))
                                    .font_medium()
                                    .text_color(state_tone)
                                    .child(state_label),
                            )
                            .child(
                                div()
                                    .id("settings-terminal-custom-close")
                                    .size(px(29.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(7.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_terminal_custom_theme_editor(window, cx);
                                    }))
                                    .child(theme::icon(IconName::X, 14., theme::text_muted()))
                                    .test_support(),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("settings-terminal-custom-body")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .p(px(14.))
                            .gap(px(10.))
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap(px(8.))
                                    .children(fields),
                            )
                            .test_support(),
                    )
                    .when_some(
                        self.terminal_layout.custom_theme_error.clone(),
                        |this, error| {
                            this.child(
                                div()
                                    .id("settings-terminal-custom-error")
                                    .px(px(16.))
                                    .pb(px(8.))
                                    .child(notice_banner(
                                        theme::danger(),
                                        IconName::CircleAlert,
                                        error,
                                    ))
                                    .test_support(),
                            )
                        },
                    )
                    .when_some(
                        self.terminal_layout.custom_theme_notice.clone(),
                        |this, notice| {
                            this.child(
                                div()
                                    .id("settings-terminal-custom-notice")
                                    .px(px(16.))
                                    .pb(px(8.))
                                    .child(notice_banner(
                                        theme::success(),
                                        IconName::CircleCheck,
                                        notice,
                                    ))
                                    .test_support(),
                            )
                        },
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(7.))
                            .px(px(16.))
                            .py(px(11.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                Button::new("settings-terminal-custom-reset")
                                    .ghost()
                                    .h(px(30.))
                                    .px(px(10.))
                                    .rounded(px(7.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.reset_terminal_custom_theme(window, cx);
                                    }))
                                    .label("恢复 Orbit 默认"),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("settings-terminal-custom-preview")
                                    .outline()
                                    .h(px(30.))
                                    .px(px(11.))
                                    .rounded(px(7.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.preview_terminal_custom_theme(cx);
                                    }))
                                    .label("预览"),
                            )
                            .child(
                                Button::new("settings-terminal-custom-apply")
                                    .primary()
                                    .h(px(30.))
                                    .px(px(12.))
                                    .rounded(px(7.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.apply_terminal_custom_theme(cx);
                                    }))
                                    .label("应用并保存"),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn terminal_keyword_editor_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(editor) = self.terminal_layout.keyword_editor.as_ref() else {
            return div().into_any_element();
        };
        let selected_color = normalize_terminal_keyword_color(&editor.color).unwrap_or("yellow");
        let color_buttons = TERMINAL_KEYWORD_COLOR_CHOICES
            .into_iter()
            .map(|(key, label)| {
                let active = selected_color == key;
                let tone = trigger_highlight_color(key);
                h_flex()
                    .id(format!("settings-terminal-keyword-color-{key}"))
                    .h(px(28.))
                    .px(px(8.))
                    .gap(px(5.))
                    .items_center()
                    .rounded(px(6.))
                    .when(active, |this| this.bg(theme::surface_hover()))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::surface_raised()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_terminal_keyword_color(key, cx);
                    }))
                    .child(div().size(px(7.)).rounded(px(999.)).bg(tone))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(if active {
                                theme::text_strong()
                            } else {
                                theme::text_muted()
                            })
                            .child(label),
                    )
                    .test_support()
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let count = self.terminal_layout.keyword_highlights.keywords.len();
        div()
            .id("settings-terminal-keywords-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(if theme::is_dark() {
                theme::hex(0x05080CE0)
            } else {
                theme::hex(0x17223166)
            })
            .child(
                v_flex()
                    .id("settings-terminal-keywords-dialog")
                    .w(px(580.))
                    .max_h(px(640.))
                    .overflow_hidden()
                    .rounded(px(13.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .shadow_lg()
                    .test_support()
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(10.))
                            .px(px(18.))
                            .py(px(13.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(
                                IconName::Highlighter,
                                trigger_highlight_color(selected_color),
                                34.,
                            ))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child("终端关键词高亮"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child(format!(
                                                "当前 {count} 个关键词 · 最多 {MAX_TERMINAL_KEYWORDS} 个，每个最多 {MAX_TERMINAL_KEYWORD_CHARS} 字符；实时画面与回放共用"
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .id("settings-terminal-keyword-close")
                                    .size(px(29.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(7.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_terminal_keyword_editor(window, cx);
                                    }))
                                    .child(theme::icon(IconName::X, 14., theme::text_muted()))
                                    .test_support(),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("settings-terminal-keyword-body")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .p(px(16.))
                            .gap(px(10.))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child("高亮颜色"),
                            )
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap(px(4.))
                                    .children(color_buttons),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child("关键词（每行一个；ASCII 不区分大小写，空行忽略，重复项自动去重）"),
                            )
                            .child(
                                div()
                                    .id("settings-terminal-keyword-input")
                                    .w_full()
                                    .min_h(px(180.))
                                    .child(
                                        Textarea::new(&editor.input)
                                            .w_full(),
                                    )
                                    .test_support(),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child("高亮覆盖分屏实时网格与 asciicast 回放；不替代、不修改现有触发器横幅与事件历史。"),
                            ),
                    )
                    .when_some(
                        self.terminal_layout.keyword_editor_error.clone(),
                        |this, error| {
                            this.child(
                                div()
                                    .id("settings-terminal-keyword-error")
                                    .px(px(16.))
                                    .pb(px(8.))
                                    .child(notice_banner(
                                        theme::danger(),
                                        IconName::CircleAlert,
                                        error,
                                    ))
                                    .test_support(),
                            )
                        },
                    )
                    .when_some(
                        self.terminal_layout.keyword_editor_notice.clone(),
                        |this, notice| {
                            this.child(
                                div()
                                    .id("settings-terminal-keyword-notice")
                                    .px(px(16.))
                                    .pb(px(8.))
                                    .child(notice_banner(
                                        theme::success(),
                                        IconName::CircleCheck,
                                        notice,
                                    ))
                                    .test_support(),
                            )
                        },
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(7.))
                            .px(px(16.))
                            .py(px(11.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child(format!("已保存 {count} 条")),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("settings-terminal-keyword-reset")
                                    .ghost()
                                    .h(px(30.))
                                    .px(px(10.))
                                    .rounded(px(7.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.reset_terminal_keywords(window, cx);
                                    }))
                                    .label("恢复默认"),
                            )
                            .child(
                                Button::new("settings-terminal-keyword-apply")
                                    .primary()
                                    .h(px(30.))
                                    .px(px(12.))
                                    .rounded(px(7.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.apply_terminal_keywords(window, cx);
                                    }))
                                    .label("应用并保存"),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn move_terminal_tab(&mut self, tab_id: u64, delta: i64, cx: &mut Context<Self>) {
        let Some(index) = self.terminal_tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        let target = index as i64 + delta;
        if target < 0 || target >= self.terminal_tabs.len() as i64 || target == index as i64 {
            return;
        }
        self.terminal_tabs.swap(index, target as usize);
        self.model.activity = format!(
            "标签已移动 · {}",
            self.terminal_tabs[target as usize].node_name
        );
        cx.notify();
    }

    pub(super) fn reorder_terminal_tab(
        &mut self,
        tab_id: u64,
        target_id: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let Some(source_index) = self.terminal_tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        if target_id == Some(tab_id) {
            return;
        }
        if let Some(target_id) = target_id
            && !self.terminal_tabs.iter().any(|tab| tab.id == target_id)
        {
            return;
        }
        let tab = self.terminal_tabs.remove(source_index);
        let name = tab.node_name.clone();
        if let Some(target_id) = target_id {
            let target_index = self
                .terminal_tabs
                .iter()
                .position(|candidate| candidate.id == target_id)
                .unwrap_or(self.terminal_tabs.len());
            self.terminal_tabs.insert(target_index, tab);
        } else {
            self.terminal_tabs.push(tab);
        }
        self.model.activity = format!("标签已重排 · {name}");
        cx.notify();
    }

    pub(super) fn toggle_terminal_recording(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        if let Some(recording) = self.terminal_layout.recordings.remove(&tab_id) {
            self.terminal_layout.last_cast_path = Some(recording.cast_path.clone());
            self.model.activity = format!("已停止终端录制：{}", recording.cast_path.display());
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.model.activity = "预览模式不会写入终端录制文件".to_owned();
            cx.notify();
            return;
        };
        let Some((safe_name, title, width, height)) = self
            .terminal_tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| {
                (
                    terminal_recording_name(&tab.node_name),
                    tab.node_name.clone(),
                    tab.snapshot.size.cols,
                    tab.snapshot.size.rows,
                )
            })
        else {
            return;
        };
        let directory = runtime.paths().data_dir.join("terminal-recordings");
        if let Err(error) = std::fs::create_dir_all(&directory) {
            self.model.activity = format!("无法创建终端录制目录：{error}");
            cx.notify();
            return;
        }
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0);
        let path = directory.join(format!("{safe_name}-{stamp}.log"));
        let cast_path = directory.join(format!("{safe_name}-{stamp}.cast"));
        let file = match std::fs::OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) => {
                self.model.activity = format!("无法创建终端录制文件：{error}");
                cx.notify();
                return;
            }
        };
        let mut cast_file = match std::fs::OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&cast_path)
        {
            Ok(file) => file,
            Err(error) => {
                let _ = std::fs::remove_file(&path);
                self.model.activity = format!("无法创建 asciicast 录制文件：{error}");
                cx.notify();
                return;
            }
        };
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        let header = serde_json::json!({
            "version": 2,
            "width": width,
            "height": height,
            "timestamp": timestamp,
            "title": title,
            "env": {
                "TERM": "xterm-256color"
            }
        });
        let mut header_bytes = serde_json::to_vec(&header).unwrap_or_default();
        header_bytes.push(b'\n');
        if let Err(error) = cast_file.write_all(&header_bytes) {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(&cast_path);
            self.model.activity = format!("无法写入 asciicast 录制头：{error}");
            cx.notify();
            return;
        }
        self.terminal_layout.recordings.insert(
            tab_id,
            TerminalRecording {
                path: path.clone(),
                cast_path: cast_path.clone(),
                file,
                cast_file,
                started: Instant::now(),
                bytes_written: 0,
                cast_events: 0,
            },
        );
        self.model.activity = format!(
            "开始录制终端输出：{} · {}",
            path.display(),
            cast_path.display()
        );
        cx.notify();
    }

    pub(super) fn open_terminal_replay_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial_path = self
            .terminal_layout
            .last_cast_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        let path_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("asciicast v2 文件路径，例如 ~/recording.cast")
        });
        path_input.update(cx, |state, cx| {
            state.set_value(initial_path, window, cx);
            state.focus(window, cx);
        });
        self.terminal_layout.replay = Some(TerminalReplayUi {
            path_input,
            player: None,
            title: None,
            error: None,
            playing: false,
            speed_index: 1,
            generation: 1,
        });
        cx.notify();
    }

    pub(super) fn close_terminal_replay_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(mut replay) = self.terminal_layout.replay.take() {
            replay.generation = replay.generation.wrapping_add(1);
            replay.playing = false;
        }
        cx.notify();
    }

    pub(super) fn load_terminal_replay(&mut self, cx: &mut Context<Self>) {
        let Some(replay) = self.terminal_layout.replay.as_ref() else {
            return;
        };
        let raw_path = replay.path_input.read(cx).value().trim().to_owned();
        let result = load_terminal_replay_file(&raw_path);
        let replay = self
            .terminal_layout
            .replay
            .as_mut()
            .expect("replay dialog remains open");
        replay.generation = replay.generation.wrapping_add(1);
        replay.playing = false;
        match result {
            Ok((path, mut player)) => {
                let _ = player.advance(Duration::ZERO);
                replay.title = player.title().map(str::to_owned);
                replay.player = Some(player);
                replay.error = None;
                self.terminal_layout.last_cast_path = Some(path);
            }
            Err(error) => {
                replay.player = None;
                replay.title = None;
                replay.error = Some(error);
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_terminal_replay_playback(&mut self, cx: &mut Context<Self>) {
        let start = {
            let Some(replay) = self.terminal_layout.replay.as_mut() else {
                return;
            };
            let Some(player) = replay.player.as_mut() else {
                replay.error = Some("请先加载有效的 asciicast v2 文件".to_owned());
                cx.notify();
                return;
            };
            if player.is_finished()
                && let Err(error) = player.seek(0.0)
            {
                replay.error = Some(format!("无法重新开始回放：{error}"));
                cx.notify();
                return;
            }
            replay.playing = !replay.playing;
            replay.error = None;
            replay.generation = replay.generation.wrapping_add(1);
            (replay.playing, replay.generation)
        };
        cx.notify();
        if start.0 {
            self.start_terminal_replay_timer(start.1, cx);
        }
    }

    pub(super) fn restart_terminal_replay(&mut self, cx: &mut Context<Self>) {
        let Some(replay) = self.terminal_layout.replay.as_mut() else {
            return;
        };
        let Some(player) = replay.player.as_mut() else {
            return;
        };
        match player.seek(0.0) {
            Ok(()) => {
                replay.playing = false;
                replay.generation = replay.generation.wrapping_add(1);
                replay.error = None;
            }
            Err(error) => replay.error = Some(format!("无法从头回放：{error}")),
        }
        cx.notify();
    }

    pub(super) fn cycle_terminal_replay_speed(&mut self, cx: &mut Context<Self>) {
        if let Some(replay) = self.terminal_layout.replay.as_mut() {
            replay.speed_index = (replay.speed_index + 1) % TERMINAL_REPLAY_SPEEDS.len();
        }
        cx.notify();
    }

    fn advance_terminal_replay(&mut self, delta: Duration, cx: &mut Context<Self>) -> bool {
        let Some(replay) = self.terminal_layout.replay.as_mut() else {
            return false;
        };
        if !replay.playing {
            return false;
        }
        let Some(player) = replay.player.as_mut() else {
            replay.playing = false;
            return false;
        };
        let speed =
            TERMINAL_REPLAY_SPEEDS[replay.speed_index.min(TERMINAL_REPLAY_SPEEDS.len() - 1)];
        let changed = player.advance(Duration::from_secs_f64(delta.as_secs_f64() * speed));
        if player.is_finished() {
            replay.playing = false;
        }
        let _ = changed;
        cx.notify();
        replay.playing
    }

    fn start_terminal_replay_timer(&mut self, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        let active = this.terminal_layout.replay.as_ref().is_some_and(|replay| {
                            replay.generation == generation && replay.playing
                        });
                        active && this.advance_terminal_replay(Duration::from_millis(50), cx)
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn terminal_replay_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(replay) = self.terminal_layout.replay.as_ref() else {
            return div().into_any_element();
        };
        let snapshot = replay.player.as_ref().map(AsciicastPlayer::snapshot);
        let duration = replay
            .player
            .as_ref()
            .map(AsciicastPlayer::duration)
            .unwrap_or(0.0);
        let position = replay
            .player
            .as_ref()
            .map(AsciicastPlayer::position)
            .unwrap_or(0.0);
        let speed =
            TERMINAL_REPLAY_SPEEDS[replay.speed_index.min(TERMINAL_REPLAY_SPEEDS.len() - 1)];
        let play_label = if replay.playing {
            "暂停"
        } else if replay
            .player
            .as_ref()
            .is_some_and(AsciicastPlayer::is_finished)
        {
            "重播"
        } else {
            "播放"
        };
        let screen = if let Some(snapshot) = snapshot.as_ref() {
            let mono = cx.theme().mono_font_family.clone();
            let font_size = self.terminal_font_size.min(12.5);
            let row_height = terminal_row_height_for_font(font_size);
            let cell_width = mono_cell_width(mono.as_ref(), font_size);
            let palette = self.terminal_layout.active_palette();
            let lines = terminal_lines(snapshot, &mono, font_size, row_height, palette);
            let keyword_overlays = terminal_keyword_overlays(
                snapshot,
                &self.terminal_layout.keyword_highlights,
                cell_width,
                row_height,
                "terminal-keyword-highlight-replay",
            );
            div()
                .id("terminal-replay-screen")
                .relative()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .overflow_hidden()
                .rounded(px(8.))
                .border_1()
                .border_color(theme::hairline_soft())
                .bg(theme::hex(palette.background))
                .p(px(14.))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .children(keyword_overlays)
                        .children(lines),
                )
                .test_support()
                .into_any_element()
        } else {
            v_flex()
                .id("terminal-replay-empty")
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme::hairline_soft())
                .bg(theme::surface_inset())
                .child(icon_tile(IconName::Play, theme::accent(), 40.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_medium()
                        .text_color(theme::text_body())
                        .child("加载 asciicast v2 文件后在此预览"),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme::text_faint())
                        .child("支持输出与终端尺寸事件，不执行录制中的输入事件"),
                )
                .test_support()
                .into_any_element()
        };
        let error = replay.error.as_ref().map(|error| {
            div()
                .id("terminal-replay-error")
                .w_full()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(7.))
                .bg(theme::danger().opacity(0.10))
                .text_size(px(11.))
                .text_color(theme::danger())
                .child(error.clone())
                .test_support()
        });
        let has_player = replay.player.is_some();
        div()
            .id("terminal-replay-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CE0))
            .test_support()
            .child(
                v_flex()
                    .id("terminal-replay-dialog")
                    .w(px(860.))
                    .h(px(650.))
                    .overflow_hidden()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .test_support()
                    .child(
                        h_flex()
                            .h(px(54.))
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(10.))
                            .px(px(18.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(IconName::Play, theme::accent(), 32.))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .text_size(px(14.5))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child("终端录制回放"),
                                    )
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child(
                                                replay
                                                    .title
                                                    .clone()
                                                    .unwrap_or_else(|| "asciicast v2".to_owned()),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .id("terminal-replay-close")
                                    .size(px(28.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(7.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_terminal_replay_dialog(cx);
                                    }))
                                    .child(theme::icon(IconName::X, 14., theme::text_muted()))
                                    .test_support(),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(8.))
                            .px(px(16.))
                            .py(px(12.))
                            .child(
                                Input::new(&replay.path_input)
                                    .id("terminal-replay-path")
                                    .flex_1(),
                            )
                            .child(
                                Button::new("terminal-replay-load")
                                    .primary()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.load_terminal_replay(cx);
                                    }))
                                    .label("加载"),
                            ),
                    )
                    .when_some(error, |this, error| this.child(div().px(px(16.)).pb(px(8.)).child(error)))
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(6.))
                            .px(px(16.))
                            .pb(px(10.))
                            .child(
                                Button::new("terminal-replay-play")
                                    .primary()
                                    .h(px(30.))
                                    .px(px(11.))
                                    .rounded(px(7.))
                                    .disabled(!has_player)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_terminal_replay_playback(cx);
                                    }))
                                    .label(play_label),
                            )
                            .child(
                                Button::new("terminal-replay-restart")
                                    .ghost()
                                    .h(px(30.))
                                    .px(px(10.))
                                    .rounded(px(7.))
                                    .disabled(!has_player)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.restart_terminal_replay(cx);
                                    }))
                                    .label("从头"),
                            )
                            .child(
                                Button::new("terminal-replay-speed")
                                    .ghost()
                                    .h(px(30.))
                                    .px(px(10.))
                                    .rounded(px(7.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cycle_terminal_replay_speed(cx);
                                    }))
                                    .label(format!("{speed:.1}x")),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .id("terminal-replay-time")
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(px(11.))
                                    .text_color(theme::text_muted())
                                    .child(format!("{position:.1}s / {duration:.1}s"))
                                    .test_support(),
                            ),
                    )
                    .child(div().flex_1().min_h_0().px(px(16.)).child(screen))
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(16.))
                            .py(px(10.))
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child("回放仅喂入输出与尺寸事件；输入事件只保留在文件元数据中，不会发送到任何会话。"),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn send_terminal_input(&mut self, tab_id: u64, payload: Vec<u8>) {
        let targets =
            if self.terminal_layout.broadcast_input && self.terminal_layout.split_tabs.len() > 1 {
                self.terminal_valid_pane_ids()
            } else {
                vec![tab_id]
            };
        for target in targets {
            let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == target) else {
                continue;
            };
            if !matches!(
                live.status,
                TerminalStatus::Connected | TerminalStatus::Connecting
            ) {
                continue;
            }
            snap_terminal_to_bottom(live);
            if !live.send_input(payload.clone())
                && let Ok(text) = String::from_utf8(payload.clone())
            {
                live.pending_commands.push(text);
            }
        }
    }

    pub(super) fn open_terminal_for_selected(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.model.selected().cloned() else {
            return;
        };
        if !node.supports_terminal() {
            self.model.activity = format!(
                "{} 使用 {}，不支持终端；请打开文件工作台",
                node.name,
                node.protocol.label()
            );
            cx.notify();
            return;
        }
        if !node.is_online() {
            self.model.activity = format!(
                "{} 当前离线，无法建立 {} 会话",
                node.name,
                node.protocol.label()
            );
            cx.notify();
            return;
        }
        let runtime = self.open_runtime();
        if runtime.is_none() && node.protocol != MachineProtocol::Telnet {
            return;
        }
        if let Some(index) = self
            .terminal_tabs
            .iter()
            .position(|tab| tab.node_id == node.id)
        {
            let tab = &self.terminal_tabs[index];
            if matches!(
                tab.status,
                TerminalStatus::Connecting | TerminalStatus::Connected
            ) {
                let tab_id = tab.id;
                self.activate_terminal_tab(tab_id, window, cx);
                return;
            }
            self.restart_terminal_tab(index, &node, window, cx);
            return;
        }

        let (cols, rows) =
            terminal_size_for_window(window, self.sidebar_width(), self.terminal_font_size);
        let Some((emulator, snapshot)) = new_terminal_emulator(cols, rows) else {
            return;
        };
        let focus = cx.focus_handle();
        let tab_id = self.next_terminal_id;
        self.next_terminal_id += 1;
        let kind = if node.protocol == MachineProtocol::Telnet {
            TerminalKind::Telnet
        } else {
            TerminalKind::Ssh
        };
        self.terminal_tabs.push(LiveTerminal {
            id: tab_id,
            node_id: node.id.clone(),
            node_name: node.name.clone(),
            endpoint: node.endpoint(),
            kind,
            emulator,
            snapshot,
            scroll_remainder: 0.,
            session: None,
            telnet_session: None,
            local_session: None,
            local_spec: None,
            status: TerminalStatus::Connecting,
            focus: focus.clone(),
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
        self.activate_terminal_tab(tab_id, window, cx);
        if let Some(runtime) = runtime {
            if node.protocol == MachineProtocol::Telnet {
                self.start_telnet_terminal_io(tab_id, node.id.clone(), (cols, rows), runtime, cx);
            } else {
                self.start_terminal_io(tab_id, node.id.clone(), (cols, rows), runtime, cx);
            }
        } else if let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) {
            let raw = telnet_demo_output();
            let cleaned = clean_terminal_output(raw);
            feed_terminal_output_with_history_guard(
                &mut live.emulator,
                &mut live.output_tail,
                &mut live.sensitive_prompt_active,
                &cleaned,
                raw,
            );
            live.output_log.push_str(&cleaned);
            live.output_log_chars = live.output_log.chars().count();
            live.snapshot = live.emulator.snapshot();
            live.status = TerminalStatus::Connected;
            self.model.activity =
                "Telnet 演示会话（预览模式，不连接真实主机；真实连接为明文协议）".to_owned();
        }
        cx.notify();
    }

    pub(super) fn open_local_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let spec = match self.local_terminal_profile.to_local_shell_spec() {
            Ok(spec) => spec,
            Err(message) => {
                self.model.activity = format!("无法启动本地终端: {message}");
                cx.notify();
                return;
            }
        };
        let (cols, rows) =
            terminal_size_for_window(window, self.sidebar_width(), self.terminal_font_size);
        let Some((emulator, snapshot)) = new_terminal_emulator(cols, rows) else {
            return;
        };
        let focus = cx.focus_handle();
        let tab_id = self.next_terminal_id;
        self.next_terminal_id += 1;
        let local_count = self
            .terminal_tabs
            .iter()
            .filter(|tab| tab.kind == TerminalKind::Local)
            .count();
        let shell_name = local_shell_display_name(&spec.program);
        let node_name = if local_count == 0 {
            format!("本地 · {shell_name}")
        } else {
            format!("本地 · {shell_name} {}", local_count + 1)
        };
        self.terminal_tabs.push(LiveTerminal {
            id: tab_id,
            node_id: format!("local-{tab_id}"),
            node_name,
            endpoint: "本地 PTY".to_owned(),
            kind: TerminalKind::Local,
            emulator,
            snapshot,
            scroll_remainder: 0.,
            session: None,
            telnet_session: None,
            local_session: None,
            local_spec: Some(spec.clone()),
            status: TerminalStatus::Connecting,
            focus: focus.clone(),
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
        self.active_terminal = Some(tab_id);
        self.model.select_section(AppSection::Terminal);
        window.focus(&focus, cx);
        self.start_local_terminal_io(tab_id, spec, (cols, rows), cx);
        cx.notify();
    }

    pub(super) fn start_local_terminal_io(
        &mut self,
        tab_id: u64,
        spec: LocalShellSpec,
        size: (u16, u16),
        cx: &mut Context<Self>,
    ) {
        let Some(generation) = self
            .terminal_tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| {
                tab.session_generation = tab.session_generation.wrapping_add(1);
                tab.session_generation
            })
        else {
            return;
        };
        let node_name = self
            .terminal_tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| tab.node_name.clone())
            .unwrap_or_default();
        let runtime = self.open_runtime();
        self.model.activity = format!("正在启动 {node_name}…");
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            match runtime {
                Some(runtime) => runtime.open_local_terminal_blocking(spec, size.0, size.1),
                None => open_local_terminal_session(spec, size.0, size.1),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let started = this.update(cx, |this, cx| {
                let Some(tab) = this.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
                    if let Ok(session) = result {
                        session.close();
                    }
                    return false;
                };
                if tab.session_generation != generation {
                    if let Ok(session) = result {
                        session.close();
                    }
                    return false;
                }
                match result {
                    Ok(session) => {
                        let current = tab.snapshot.size;
                        let _ = session.resize(current.cols, current.rows);
                        for payload in tab.pending_commands.drain(..) {
                            session.send_input(payload.into_bytes());
                        }
                        tab.local_session = Some(session);
                        tab.status = TerminalStatus::Connected;
                        this.model.activity = format!("{node_name} 已启动 · 本地 PTY 就绪");
                        cx.notify();
                        true
                    }
                    Err(error) => {
                        tab.status = TerminalStatus::Failed(format!(
                            "无法启动本地终端 ({}): {error}",
                            error.code()
                        ));
                        this.model.activity =
                            format!("{node_name} 本地终端失败 ({}): {error}", error.code());
                        cx.notify();
                        false
                    }
                }
            });
            if let Ok(true) = started {
                let _ = this.update(cx, |this, cx| {
                    this.start_terminal_pump(tab_id, generation, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn restart_local_terminal_tab(
        &mut self,
        index: usize,
        spec: LocalShellSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab_id) = self.terminal_tabs.get(index).map(|tab| tab.id) {
            self.clear_terminal_images_for_tab(tab_id);
        }
        if let Some(session_id) = self.terminal_tabs.get(index).map(LiveTerminal::dom_key) {
            self.terminal_triggers.close_session(&session_id);
        }
        let (cols, rows) =
            terminal_size_for_window(window, self.sidebar_width(), self.terminal_font_size);
        let Some((emulator, snapshot)) = new_terminal_emulator(cols, rows) else {
            return;
        };
        let (tab_id, focus) = {
            let tab = &mut self.terminal_tabs[index];
            tab.close_sessions();
            tab.kind = TerminalKind::Local;
            tab.emulator = emulator;
            tab.snapshot = snapshot;
            tab.scroll_remainder = 0.;
            tab.status = TerminalStatus::Connecting;
            tab.selection = None;
            tab.search = None;
            tab.command_drawer_open = false;
            tab.output_tail.clear();
            tab.sensitive_prompt_active = false;
            tab.local_spec = Some(spec.clone());
            (tab.id, tab.focus.clone())
        };
        self.active_terminal = Some(tab_id);
        window.focus(&focus, cx);
        self.model.select_section(AppSection::Terminal);
        self.start_local_terminal_io(tab_id, spec, (cols, rows), cx);
        cx.notify();
    }

    pub(super) fn restart_terminal_tab(
        &mut self,
        index: usize,
        node: &NodeSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !node.supports_terminal() {
            self.model.activity = format!(
                "{} 使用 {}，不支持终端；请打开文件工作台",
                node.name,
                node.protocol.label()
            );
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        if let Some(tab_id) = self.terminal_tabs.get(index).map(|tab| tab.id) {
            self.clear_terminal_images_for_tab(tab_id);
        }
        if let Some(session_id) = self.terminal_tabs.get(index).map(LiveTerminal::dom_key) {
            self.terminal_triggers.close_session(&session_id);
        }
        let (cols, rows) =
            terminal_size_for_window(window, self.sidebar_width(), self.terminal_font_size);
        let Some((emulator, snapshot)) = new_terminal_emulator(cols, rows) else {
            return;
        };
        let (tab_id, focus) = {
            let tab = &mut self.terminal_tabs[index];
            tab.close_sessions();
            tab.kind = if node.protocol == MachineProtocol::Telnet {
                TerminalKind::Telnet
            } else {
                TerminalKind::Ssh
            };
            tab.local_spec = None;
            tab.node_name = node.name.clone();
            tab.endpoint = node.endpoint();
            tab.emulator = emulator;
            tab.snapshot = snapshot;
            tab.scroll_remainder = 0.;
            tab.status = TerminalStatus::Connecting;
            tab.selection = None;
            tab.search = None;
            tab.command_drawer_open = false;
            tab.output_tail.clear();
            tab.sensitive_prompt_active = false;
            (tab.id, tab.focus.clone())
        };
        self.active_terminal = Some(tab_id);
        window.focus(&focus, cx);
        if node.protocol == MachineProtocol::Telnet {
            self.start_telnet_terminal_io(tab_id, node.id.clone(), (cols, rows), runtime, cx);
        } else {
            self.start_terminal_io(tab_id, node.id.clone(), (cols, rows), runtime, cx);
        }
        cx.notify();
    }

    pub(super) fn start_terminal_io(
        &mut self,
        tab_id: u64,
        node_id: String,
        size: (u16, u16),
        runtime: NativeRuntime,
        cx: &mut Context<Self>,
    ) {
        let Some(generation) = self
            .terminal_tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| {
                tab.session_generation = tab.session_generation.wrapping_add(1);
                tab.session_generation
            })
        else {
            return;
        };
        let node_name = self
            .terminal_tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| tab.node_name.clone())
            .unwrap_or_default();
        self.model.activity = format!("正在建立 {node_name} 的 SSH 会话…");
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.open_terminal_blocking(&node_id, size.0, size.1) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let started = this.update(cx, |this, cx| {
                let Some(tab) = this.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
                    if let Ok(session) = result {
                        session.close();
                    }
                    return false;
                };
                if tab.session_generation != generation {
                    if let Ok(session) = result {
                        session.close();
                    }
                    return false;
                };
                match result {
                    Ok(session) => {
                        for payload in tab.pending_commands.drain(..) {
                            session.send_input(payload.into_bytes());
                        }
                        tab.session = Some(session);
                        true
                    }
                    Err(error) => {
                        tab.status = TerminalStatus::Failed(format!(
                            "无法建立 SSH 会话 ({}): {error}",
                            error.code()
                        ));
                        this.model.activity =
                            format!("{node_name} 会话失败 ({}): {error}", error.code());
                        cx.notify();
                        false
                    }
                }
            });
            if let Ok(true) = started {
                let _ = this.update(cx, |this, cx| {
                    this.start_terminal_pump(tab_id, generation, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn start_telnet_terminal_io(
        &mut self,
        tab_id: u64,
        node_id: String,
        size: (u16, u16),
        runtime: NativeRuntime,
        cx: &mut Context<Self>,
    ) {
        let Some(generation) = self
            .terminal_tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| {
                tab.session_generation = tab.session_generation.wrapping_add(1);
                tab.session_generation
            })
        else {
            return;
        };
        let node_name = self
            .terminal_tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| tab.node_name.clone())
            .unwrap_or_default();
        self.model.activity = format!("正在建立 {node_name} 的 Telnet 明文会话…");
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.open_telnet_terminal_blocking(&node_id, size.0, size.1) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let mut failure_activity = None;
                let started = {
                    let Some(tab) = this.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id)
                    else {
                        if let Ok(session) = result {
                            session.close();
                        }
                        return;
                    };
                    if tab.session_generation != generation {
                        if let Ok(session) = result {
                            session.close();
                        }
                        return;
                    }
                    match result {
                        Ok(session) => {
                            for payload in tab.pending_commands.drain(..) {
                                session.send_input(payload.into_bytes());
                            }
                            tab.telnet_session = Some(session);
                            true
                        }
                        Err(error) => {
                            tab.status = TerminalStatus::Failed(format!(
                                "无法建立 Telnet 会话 ({}): {error}",
                                error.code()
                            ));
                            failure_activity = Some(format!(
                                "{node_name} Telnet 会话失败 ({}): {error}",
                                error.code()
                            ));
                            false
                        }
                    }
                };
                if let Some(activity) = failure_activity {
                    this.model.activity = activity;
                }
                if started {
                    this.start_terminal_pump(tab_id, generation, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn start_terminal_pump(
        &mut self,
        tab_id: u64,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(keep_going) = this.update(cx, |this, cx| {
                    this.pump_terminal_events(tab_id, generation, cx)
                }) else {
                    break;
                };
                if !keep_going {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(25))
                    .await;
            }
        })
        .detach();
    }

    pub(super) fn pump_terminal_events(
        &mut self,
        tab_id: u64,
        generation: u64,
        cx: &mut Context<Self>,
    ) -> bool {
        let (events, prompts, closed, node_name, session_id, host, group) = {
            let Some(tab) = self.terminal_tabs.iter().find(|tab| tab.id == tab_id) else {
                return false;
            };
            if tab.session_generation != generation {
                return false;
            }
            if tab.session.is_none() && tab.telnet_session.is_none() && tab.local_session.is_none()
            {
                return true;
            }
            (
                tab.drain_events(),
                tab.session
                    .as_ref()
                    .map(TerminalSession::drain_prompts)
                    .unwrap_or_default(),
                tab.sessions_closed(),
                tab.node_name.clone(),
                tab.dom_key(),
                (tab.kind == TerminalKind::Ssh)
                    .then(|| {
                        self.model
                            .nodes
                            .iter()
                            .find(|node| node.id == tab.node_id)
                            .map(|node| node.host.clone())
                    })
                    .flatten(),
                (tab.kind == TerminalKind::Ssh)
                    .then(|| {
                        self.model
                            .nodes
                            .iter()
                            .find(|node| node.id == tab.node_id)
                            .map(|node| node.group.clone())
                            .filter(|group| !group.trim().is_empty())
                    })
                    .flatten(),
            )
        };
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return false;
        };
        let is_telnet = live.kind == TerminalKind::Telnet;

        let mut changed = false;
        let mut activity: Option<String> = None;
        let mut terminal_ended = false;
        let mut trigger_ops = Vec::new();
        let mut raw_bells = 0usize;
        let mut recording_chunks = Vec::new();
        let mut recording_cast_chunks = Vec::new();
        for event in events {
            match event {
                TerminalSessionEvent::Connected => {
                    live.status = TerminalStatus::Connected;
                    let transport = match live.kind {
                        TerminalKind::Ssh => "SSH 会话",
                        TerminalKind::Telnet => "Telnet 会话",
                        TerminalKind::Local => "本地 PTY",
                    };
                    activity = Some(format!("{node_name} 已连接 · {transport}就绪"));
                    changed = true;
                }
                TerminalSessionEvent::Data(data) => {
                    let paused_before = live.sensitive_prompt_active
                        || live.emulator.history_paused()
                        || live.auth_prompt.is_some();
                    let cleaned = clean_terminal_output(&data);
                    let added = cleaned.chars().count();
                    let removed = push_bounded_session_log(
                        &mut live.output_log,
                        &cleaned,
                        &mut live.output_log_truncated,
                    );
                    live.output_log_chars = live.output_log_chars + added - removed;
                    feed_terminal_output_with_history_guard(
                        &mut live.emulator,
                        &mut live.output_tail,
                        &mut live.sensitive_prompt_active,
                        &cleaned,
                        &data,
                    );
                    let paused_after = live.sensitive_prompt_active
                        || live.emulator.history_paused()
                        || live.auth_prompt.is_some();
                    raw_bells += live
                        .emulator
                        .drain_events()
                        .into_iter()
                        .filter(|event| matches!(event, orbit_terminal::EmulatorEvent::Bell))
                        .count();
                    recording_chunks.push(cleaned.clone());
                    recording_cast_chunks.push(String::from_utf8_lossy(&data).into_owned());
                    if !is_telnet {
                        if paused_after {
                            trigger_ops.push(TerminalTriggerPumpOp::Pause(true));
                        } else if paused_before {
                            trigger_ops.push(TerminalTriggerPumpOp::Pause(false));
                        } else {
                            trigger_ops.push(TerminalTriggerPumpOp::Feed(cleaned));
                        }
                    }
                    changed = true;
                }
                TerminalSessionEvent::Exited(code) => {
                    live.status = TerminalStatus::Closed;
                    activity = Some(match code {
                        Some(code) => format!("{node_name} 会话已退出 · exit {code}"),
                        None => format!("{node_name} 会话已退出"),
                    });
                    changed = true;
                }
                TerminalSessionEvent::Error(message) => {
                    live.status = TerminalStatus::Failed(message.clone());
                    activity = Some(format!("{node_name} 终端错误: {message}"));
                    changed = true;
                    terminal_ended = true;
                }
                TerminalSessionEvent::Closed => {
                    if !matches!(live.status, TerminalStatus::Failed(_)) {
                        live.status = TerminalStatus::Closed;
                        activity = Some(format!("{node_name} 会话已结束"));
                    }
                    changed = true;
                    terminal_ended = true;
                }
            }
        }
        if let Some(prompt) = prompts.into_iter().last()
            && !terminal_ended
        {
            live.auth_prompt = Some(TerminalAuthPromptUi::new(prompt));
            activity = Some(format!("{node_name} 需要完成 SSH 认证"));
            trigger_ops.push(TerminalTriggerPumpOp::Pause(true));
            changed = true;
        }
        if terminal_ended {
            live.auth_prompt = None;
            trigger_ops.push(TerminalTriggerPumpOp::Close);
        }
        if changed {
            live.selection = None;
            live.snapshot = live.emulator.snapshot();
        }
        let refresh_search = changed
            && live
                .search
                .as_ref()
                .is_some_and(|search| !search.query.is_empty());
        if !recording_chunks.is_empty()
            && let Some(recording) = self.terminal_layout.recordings.get_mut(&tab_id)
        {
            let mut failure = None;
            let mut cast_chunks = recording_cast_chunks.into_iter();
            for chunk in recording_chunks {
                let cast_chunk = cast_chunks.next().unwrap_or_else(|| chunk.clone());
                let bytes = chunk.as_bytes();
                match recording.file.write_all(bytes) {
                    Ok(()) => {
                        recording.bytes_written = recording
                            .bytes_written
                            .saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
                    }
                    Err(error) => {
                        failure = Some(error.to_string());
                        break;
                    }
                }
                let elapsed = recording.started.elapsed().as_secs_f64();
                let event = match serde_json::to_string(&(elapsed, "o", cast_chunk)) {
                    Ok(event) => event,
                    Err(error) => {
                        failure = Some(error.to_string());
                        break;
                    }
                };
                if let Err(error) = recording
                    .cast_file
                    .write_all(event.as_bytes())
                    .and_then(|_| recording.cast_file.write_all(b"\n"))
                {
                    failure = Some(error.to_string());
                    break;
                }
                recording.cast_events = recording.cast_events.saturating_add(1);
            }
            if let Some(error) = failure {
                self.terminal_layout.recordings.remove(&tab_id);
                activity = Some(format!("终端录制写入失败，已停止：{error}"));
            }
        }
        if let Some(message) = activity {
            self.model.activity = message;
        }
        let now_ms = terminal_trigger_now_ms();
        let mut trigger_changed = false;
        for operation in trigger_ops {
            match operation {
                TerminalTriggerPumpOp::Pause(active) => {
                    self.terminal_triggers
                        .engine
                        .set_sensitive_prompt(&session_id, active);
                }
                TerminalTriggerPumpOp::Feed(output) => {
                    trigger_changed |= self.feed_terminal_trigger_output(
                        &session_id,
                        host.as_deref(),
                        group.as_deref(),
                        &output,
                        now_ms,
                    );
                }
                TerminalTriggerPumpOp::Close => {
                    self.terminal_triggers.close_session(&session_id);
                    self.terminal_triggers.clear_transient_title(&session_id);
                }
            }
        }
        if raw_bells > 0 && !is_telnet {
            trigger_changed |=
                self.emit_terminal_trigger_bell(&session_id, &node_name, "终端响铃", now_ms);
        }
        if !terminal_ended {
            trigger_changed |= self.poll_terminal_triggers(now_ms, cx);
        }
        if changed || trigger_changed {
            cx.notify();
        }
        if refresh_search {
            self.refresh_terminal_search(tab_id, false, cx);
        }
        !terminal_ended && !closed
    }

    pub(super) fn close_terminal_tab(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        if let Some(index) = self.terminal_tabs.iter().position(|tab| tab.id == tab_id) {
            if self.terminal_layout.ime.tab_id == Some(tab_id) {
                self.clear_terminal_ime();
            }
            self.clear_terminal_images_for_tab(tab_id);
            let session_id = self.terminal_tabs[index].dom_key();
            self.terminal_triggers.close_session(&session_id);
            self.terminal_layout.recordings.remove(&tab_id);
            self.terminal_layout.command_suggestions.remove(&tab_id);
            self.terminal_layout.split_tabs.retain(|id| *id != tab_id);
            if self.terminal_layout.split_tabs.len() <= 1 {
                self.terminal_layout.split_tabs.clear();
            }
            let mut removed = self.terminal_tabs.remove(index);
            removed.close_sessions();
            if self.active_terminal == Some(tab_id) {
                self.active_terminal = self
                    .terminal_layout
                    .split_tabs
                    .first()
                    .copied()
                    .or_else(|| self.terminal_tabs.get(index).map(|tab| tab.id))
                    .or_else(|| self.terminal_tabs.last().map(|tab| tab.id));
            }
            self.model.activity = format!("已关闭 {} 的终端标签", removed.node_name);
            cx.notify();
        }
    }

    pub(super) fn close_terminal_session(&mut self, cx: &mut Context<Self>) {
        if let Some(tab_id) = self.active_terminal {
            self.close_terminal_tab(tab_id, cx);
        }
    }

    pub(super) fn reconnect_terminal_tab(
        &mut self,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.terminal_tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        if self.terminal_tabs[index].kind == TerminalKind::Local {
            match self.terminal_tabs[index]
                .local_spec
                .clone()
                .map(Ok)
                .unwrap_or_else(|| self.local_terminal_profile.to_local_shell_spec())
            {
                Ok(spec) => self.restart_local_terminal_tab(index, spec, window, cx),
                Err(message) => {
                    if let Some(tab) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) {
                        tab.status = TerminalStatus::Failed(format!("无法启动本地终端: {message}"));
                    }
                    self.model.activity = format!("无法重启本地终端: {message}");
                    cx.notify();
                }
            }
            return;
        }
        let node_id = self.terminal_tabs[index].node_id.clone();
        let Some(node) = self
            .model
            .nodes
            .iter()
            .find(|node| node.id == node_id)
            .cloned()
        else {
            if let Some(tab) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) {
                tab.status = TerminalStatus::Failed("节点已从工作区删除".to_owned());
            }
            cx.notify();
            return;
        };
        self.restart_terminal_tab(index, &node, window, cx);
    }

    pub(super) fn handle_terminal_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(tab_id) = self.active_terminal else {
            return;
        };
        if self.terminal_layout.context_menu.is_some() {
            if event.keystroke.key.eq_ignore_ascii_case("escape") {
                self.close_terminal_context_menu(cx);
                cx.stop_propagation();
                return;
            }
            self.terminal_layout.context_menu = None;
        }
        if self
            .terminal_tabs
            .iter()
            .any(|tab| tab.id == tab_id && tab.auth_prompt.is_some())
        {
            self.handle_terminal_auth_prompt_key(tab_id, event, cx);
            cx.stop_propagation();
            return;
        }
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.to_ascii_lowercase();
        if self.terminal_layout.ime.tab_id == Some(tab_id)
            && !self.terminal_layout.ime.text.is_empty()
        {
            if key == "escape" {
                self.clear_terminal_ime();
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        if modifiers.alt && modifiers.shift && !modifiers.control && !modifiers.platform {
            match key.as_str() {
                "left" => {
                    self.move_terminal_tab(tab_id, -1, cx);
                    cx.stop_propagation();
                    return;
                }
                "right" => {
                    self.move_terminal_tab(tab_id, 1, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        let copy_shortcut = key == "c"
            && ((modifiers.platform && !modifiers.control)
                || (modifiers.control && modifiers.shift));
        if copy_shortcut {
            self.copy_terminal_selection(cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        if modifiers.shift && !modifiers.control && !modifiers.alt && !modifiers.platform {
            let handled = match key.as_str() {
                "pageup" => {
                    live.emulator.scroll_page_up();
                    true
                }
                "pagedown" => {
                    live.emulator.scroll_page_down();
                    true
                }
                "home" => {
                    live.emulator.scroll_to_top();
                    true
                }
                "end" => {
                    live.emulator.scroll_to_bottom();
                    true
                }
                _ => false,
            };
            if handled {
                live.scroll_remainder = 0.;
                live.snapshot = live.emulator.snapshot();
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        if live.auth_prompt.is_some()
            || !matches!(
                live.status,
                TerminalStatus::Connected | TerminalStatus::Connecting
            )
        {
            return;
        }
        let paste_shortcut = (modifiers.platform && key == "v")
            || (modifiers.control && modifiers.shift && key == "v");
        if paste_shortcut {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.send_terminal_paste_text(tab_id, &text);
            }
            cx.stop_propagation();
            return;
        }
        if modifiers.platform {
            return;
        }
        let application_cursor = live.snapshot.application_cursor;
        let bytes = terminal_bytes_for_keystroke(&event.keystroke, application_cursor);
        if let Some(bytes) = bytes {
            self.send_terminal_input(tab_id, bytes);
            cx.stop_propagation();
        }
    }

    fn handle_terminal_auth_prompt_key(
        &mut self,
        tab_id: u64,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.to_ascii_lowercase();
        let paste_shortcut = (modifiers.platform && key == "v")
            || (modifiers.control && modifiers.shift && key == "v");
        let pasted = paste_shortcut
            .then(|| cx.read_from_clipboard().and_then(|item| item.text()))
            .flatten();
        let pasted = pasted.map(SecretString::from);
        if !paste_shortcut && key == "escape" {
            self.cancel_terminal_auth_prompt(tab_id, cx);
            return;
        }
        if !paste_shortcut && key == "enter" {
            self.submit_terminal_auth_prompt(tab_id, cx);
            return;
        }

        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        let Some(prompt) = live.auth_prompt.as_mut() else {
            return;
        };
        let field_count = prompt.prompt.prompts.len();

        if paste_shortcut {
            if let Some(text) = pasted.as_ref()
                && prompt.active < field_count
            {
                let answer = &mut prompt.answers[prompt.active];
                let cursor = &mut prompt.cursors[prompt.active];
                for character in text
                    .expose()
                    .chars()
                    .filter(|character| !character.is_control())
                {
                    insert_terminal_auth_answer(answer, cursor, character);
                }
            }
            cx.notify();
            return;
        }
        if modifiers.platform || modifiers.control || modifiers.alt {
            return;
        }
        match key.as_str() {
            "tab" if field_count > 0 => {
                if modifiers.shift {
                    prompt.active = (prompt.active + field_count - 1) % field_count;
                } else {
                    prompt.active = (prompt.active + 1) % field_count;
                }
                cx.notify();
                return;
            }
            "down" if field_count > 0 => {
                prompt.active = (prompt.active + 1) % field_count;
                cx.notify();
                return;
            }
            "up" if field_count > 0 => {
                prompt.active = (prompt.active + field_count - 1) % field_count;
                cx.notify();
                return;
            }
            _ => {}
        }
        if prompt.active >= field_count {
            return;
        }
        let answer = &mut prompt.answers[prompt.active];
        let cursor = &mut prompt.cursors[prompt.active];
        match key.as_str() {
            "backspace" => {
                remove_terminal_auth_answer_before(answer, cursor);
            }
            "delete" => {
                remove_terminal_auth_answer_at(answer, cursor);
            }
            "left" => {
                *cursor = cursor.saturating_sub(1);
            }
            "right" => {
                *cursor = (*cursor + 1).min(answer.expose().chars().count());
            }
            "home" => {
                *cursor = 0;
            }
            "end" => {
                *cursor = answer.expose().chars().count();
            }
            _ => {
                if let Some(text) = event.keystroke.key_char.as_deref() {
                    for character in text.chars().filter(|character| !character.is_control()) {
                        insert_terminal_auth_answer(answer, cursor, character);
                    }
                }
            }
        }
        cx.notify();
    }

    fn submit_terminal_auth_prompt(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        let session_id = live.dom_key();
        let Some(prompt) = live.auth_prompt.take() else {
            return;
        };
        let node_name = live.node_name.clone();
        let submitted = live
            .session
            .as_ref()
            .is_some_and(|session| session.respond_prompt(prompt.prompt.id, prompt.answers));
        let paused = live.sensitive_prompt_active || live.emulator.history_paused();
        self.terminal_triggers
            .engine
            .set_sensitive_prompt(&session_id, paused);
        self.model.activity = if submitted {
            format!("{node_name} 已提交 SSH 认证响应")
        } else {
            format!("{node_name} 的 SSH 认证提示已失效，请重新连接")
        };
        cx.notify();
    }

    fn cancel_terminal_auth_prompt(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        let session_id = live.dom_key();
        let Some(prompt) = live.auth_prompt.take() else {
            return;
        };
        let node_name = live.node_name.clone();
        let cancelled = live
            .session
            .as_ref()
            .is_some_and(|session| session.cancel_prompt(prompt.prompt.id));
        let paused = live.sensitive_prompt_active || live.emulator.history_paused();
        self.terminal_triggers
            .engine
            .set_sensitive_prompt(&session_id, paused);
        self.model.activity = if cancelled {
            format!("{node_name} 已取消 SSH 认证")
        } else {
            format!("{node_name} 的 SSH 认证提示已失效")
        };
        cx.notify();
    }

    pub(super) fn begin_terminal_selection(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_id) = self.active_terminal else {
            return;
        };
        let cell_width = {
            let mono = cx.theme().mono_font_family.clone();
            mono_cell_width(mono.as_ref(), self.terminal_font_size)
        };
        let row_height = terminal_row_height_for_font(self.terminal_font_size);
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        let Some(bounds) = live.grid_bounds.get() else {
            return;
        };
        let Some(point) =
            terminal_point_in_bounds(bounds, position, &live.snapshot, cell_width, row_height)
        else {
            return;
        };
        live.selection = Some(TerminalSelection {
            anchor: point,
            focus: point,
        });
        cx.notify();
    }

    pub(super) fn update_terminal_selection(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_id) = self.active_terminal else {
            return;
        };
        let cell_width = {
            let mono = cx.theme().mono_font_family.clone();
            mono_cell_width(mono.as_ref(), self.terminal_font_size)
        };
        let row_height = terminal_row_height_for_font(self.terminal_font_size);
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        if live.selection.is_none() {
            return;
        }
        let Some(bounds) = live.grid_bounds.get() else {
            return;
        };
        let Some(point) =
            terminal_point_in_bounds(bounds, position, &live.snapshot, cell_width, row_height)
        else {
            return;
        };
        if let Some(selection) = live.selection.as_mut()
            && selection.focus != point
        {
            selection.focus = point;
            cx.notify();
        }
    }

    pub(super) fn terminal_selection_text(&self) -> Option<String> {
        let tab_id = self.active_terminal?;
        let live = self.terminal_tabs.iter().find(|tab| tab.id == tab_id)?;
        let selection = live.selection?;
        let (start, end) = selection.ordered();
        let rows = usize::from(live.snapshot.size.rows);
        let cols = usize::from(live.snapshot.size.cols);
        if rows == 0 || cols == 0 {
            return None;
        }
        let start_row = start.0.min(rows - 1);
        let end_row = end.0.min(rows - 1);
        let mut lines = Vec::with_capacity(end_row.saturating_sub(start_row) + 1);
        for row in start_row..=end_row {
            let first_column = if row == start_row {
                start.1.min(cols - 1)
            } else {
                0
            };
            let last_column = if row == end_row {
                end.1.min(cols - 1)
            } else {
                cols - 1
            };
            let mut line = String::new();
            for column in first_column..=last_column {
                line.push(
                    live.snapshot
                        .cell(row, column)
                        .map(normalized_cell_char)
                        .unwrap_or(' '),
                );
            }
            lines.push(line.trim_end().to_owned());
        }
        Some(lines.join("\n"))
    }

    pub(super) fn copy_terminal_selection(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.terminal_selection_text() else {
            self.model.activity = "当前没有可复制的终端选区".to_owned();
            return;
        };
        let count = text.chars().count();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.model.activity = format!("已复制终端选区 · {count} 个字符");
    }

    pub(super) fn open_terminal_context_menu(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_id) = self.active_terminal else {
            return;
        };
        let Some(live) = self.terminal_tabs.iter().find(|tab| tab.id == tab_id) else {
            return;
        };
        let Some(bounds) = live.grid_bounds.get() else {
            return;
        };
        let max_x = (bounds.size.width.as_f32() - 220.).max(0.);
        let max_y = (bounds.size.height.as_f32() - 258.).max(0.);
        let x = (position.x - bounds.origin.x).as_f32().clamp(0., max_x);
        let y = (position.y - bounds.origin.y).as_f32().clamp(0., max_y);
        self.terminal_layout.context_menu = Some(TerminalContextMenu { tab_id, x, y });
        cx.notify();
    }

    pub(super) fn close_terminal_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.terminal_layout.context_menu.take().is_some() {
            cx.notify();
        }
    }

    fn terminal_context_menu_contains(&self, position: Point<Pixels>) -> bool {
        let Some(menu) = self.terminal_layout.context_menu else {
            return false;
        };
        let Some(bounds) = self
            .terminal_tabs
            .iter()
            .find(|tab| tab.id == menu.tab_id)
            .and_then(|tab| tab.grid_bounds.get())
        else {
            return false;
        };
        let x = (position.x - bounds.origin.x).as_f32();
        let y = (position.y - bounds.origin.y).as_f32();
        x >= menu.x && x <= menu.x + 220. && y >= menu.y && y <= menu.y + 260.
    }

    pub(super) fn select_all_terminal_text(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        let rows = usize::from(live.snapshot.size.rows);
        let columns = usize::from(live.snapshot.size.cols);
        if rows == 0 || columns == 0 {
            return;
        }
        live.selection = Some(TerminalSelection {
            anchor: (0, 0),
            focus: (rows - 1, columns - 1),
        });
        self.terminal_layout.context_menu = None;
        self.model.activity = "已选择终端当前屏幕全部文本".to_owned();
        cx.notify();
    }

    pub(super) fn paste_terminal_from_context_menu(
        &mut self,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminal_layout.context_menu = None;
        let Some(live) = self.terminal_tabs.iter().find(|tab| tab.id == tab_id) else {
            return;
        };
        if !matches!(
            live.status,
            TerminalStatus::Connected | TerminalStatus::Connecting
        ) {
            self.model.activity = "当前终端不可输入，无法粘贴".to_owned();
            cx.notify();
            return;
        }
        let focus = live.focus.clone();
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.send_terminal_paste_text(tab_id, &text);
        } else {
            self.model.activity = "剪贴板中没有可粘贴的文本".to_owned();
        }
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn open_terminal_hyperlink_at(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab_id) = self.active_terminal else {
            return false;
        };
        let cell_width = {
            let mono = cx.theme().mono_font_family.clone();
            mono_cell_width(mono.as_ref(), self.terminal_font_size)
        };
        let row_height = terminal_row_height_for_font(self.terminal_font_size);
        let Some(live) = self.terminal_tabs.iter().find(|tab| tab.id == tab_id) else {
            return false;
        };
        let Some(bounds) = live.grid_bounds.get() else {
            return false;
        };
        let Some((row, column)) =
            terminal_point_in_bounds(bounds, position, &live.snapshot, cell_width, row_height)
        else {
            return false;
        };
        let Some(url) = terminal_hyperlink_from_snapshot(&live.snapshot, row, column) else {
            return false;
        };
        cx.open_url(&url);
        self.model.activity = format!("已用系统默认应用打开终端链接：{url}");
        true
    }

    pub(super) fn toggle_terminal_search(
        &mut self,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        if let Some(search) = tab.search.as_ref() {
            let input = search.input.clone();
            input.update(cx, |state, cx| state.focus(window, cx));
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索终端输出"));
        let subscription = cx.subscribe(&input, move |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.refresh_terminal_search(tab_id, true, cx);
            }
        });
        tab.search = Some(TerminalSearch {
            input: input.clone(),
            _subscription: subscription,
            query: String::new(),
            matches: Vec::new(),
            active: None,
        });
        input.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(super) fn close_terminal_search(
        &mut self,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        tab.search = None;
        let focus = tab.focus.clone();
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn refresh_terminal_search(
        &mut self,
        tab_id: u64,
        jump: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        let Some(search) = tab.search.as_ref() else {
            return;
        };
        let query = search.input.read(cx).value().to_string();
        let query_changed = search.query != query;
        let current_active = search.active;
        let matches = tab.emulator.search(&query, true);
        let active = if matches.is_empty() {
            None
        } else if query_changed {
            Some(0)
        } else {
            Some(current_active.unwrap_or(0).min(matches.len() - 1))
        };
        if jump && let Some(index) = active {
            let target = matches[index];
            if tab.emulator.scroll_to_line(target.line) {
                tab.snapshot = tab.emulator.snapshot();
                tab.selection = None;
            }
        }
        if let Some(search) = tab.search.as_mut() {
            search.query = query;
            search.matches = matches;
            search.active = active;
        }
        cx.notify();
    }

    pub(super) fn jump_terminal_search(
        &mut self,
        tab_id: u64,
        forward: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        let Some(search) = tab.search.as_mut() else {
            return;
        };
        if search.matches.is_empty() {
            return;
        }
        let count = search.matches.len();
        let next = match (search.active, forward) {
            (Some(index), true) => (index + 1) % count,
            (Some(index), false) => (index + count - 1) % count,
            (None, true) => 0,
            (None, false) => count - 1,
        };
        search.active = Some(next);
        let target = search.matches[next];
        if tab.emulator.scroll_to_line(target.line) {
            tab.snapshot = tab.emulator.snapshot();
            tab.selection = None;
        }
        cx.notify();
    }

    pub(super) fn handle_terminal_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let row_height = terminal_row_height_for_font(self.terminal_font_size);
        let Some(tab_id) = self.active_terminal else {
            return;
        };
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        if live.snapshot.alternate_screen
            || !matches!(
                live.status,
                TerminalStatus::Connected | TerminalStatus::Connecting
            )
        {
            return;
        }
        let pixels = match event.delta {
            ScrollDelta::Pixels(delta) => delta.y.as_f32(),
            ScrollDelta::Lines(delta) => delta.y * row_height,
        };
        if pixels == 0. {
            return;
        }
        if live.snapshot.display_offset == 0 && pixels < 0. {
            live.scroll_remainder = 0.;
            return;
        }
        let total = live.scroll_remainder + pixels;
        let lines = (total / row_height).trunc();
        if lines == 0. {
            live.scroll_remainder = total;
            return;
        }
        let lines = lines as i32;
        live.scroll_remainder = total - lines as f32 * row_height;
        let before = live.snapshot.display_offset;
        live.emulator.scroll_display(lines);
        live.snapshot = live.emulator.snapshot();
        live.selection = None;
        if live.snapshot.display_offset == before
            || (live.snapshot.display_offset == 0 && lines < 0)
        {
            live.scroll_remainder = 0.;
        }
        cx.notify();
    }

    pub(super) fn scroll_active_terminal_to_bottom(&mut self, cx: &mut Context<Self>) {
        let Some(tab_id) = self.active_terminal else {
            return;
        };
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        snap_terminal_to_bottom(live);
        cx.notify();
    }

    pub(super) fn sync_terminal_sizes(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (cols, rows) =
            terminal_size_for_window(window, self.sidebar_width(), self.terminal_font_size);
        let mut changed = false;
        for tab in &mut self.terminal_tabs {
            if tab.snapshot.size.cols == cols && tab.snapshot.size.rows == rows {
                continue;
            }
            let Ok(size) = TerminalSize::new(cols, rows) else {
                continue;
            };
            if tab.emulator.resize(size).is_err() {
                continue;
            }
            let _ = tab.resize_session(cols, rows);
            tab.snapshot = tab.emulator.snapshot();
            tab.scroll_remainder = 0.;
            tab.selection = None;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    pub(super) fn terminal_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.model.selected().cloned();
        let online = selected.as_ref().is_some_and(NodeSummary::is_online);
        let active = self
            .active_terminal
            .and_then(|id| self.terminal_tabs.iter().find(|tab| tab.id == id));
        let pane_ids = if self.terminal_layout.split_tabs.len() > 1 {
            self.terminal_valid_pane_ids()
        } else {
            Vec::new()
        };

        let body = if let Some(tab) = active {
            if pane_ids.len() > 1 {
                let mut panes = Vec::new();
                for tab_id in &pane_ids {
                    let Some(pane_tab) = self
                        .terminal_tabs
                        .iter()
                        .find(|candidate| candidate.id == *tab_id)
                    else {
                        continue;
                    };
                    let display_title = self
                        .terminal_triggers
                        .transient_title(&pane_tab.dom_key())
                        .unwrap_or(&pane_tab.node_name)
                        .to_owned();
                    let focused = self.active_terminal == Some(*tab_id);
                    panes.push(
                        div()
                            .id(format!("terminal-pane-{tab_id}"))
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .h_full()
                            .overflow_hidden()
                            .border_1()
                            .border_color(if focused {
                                theme::accent().opacity(0.45)
                            } else {
                                theme::transparent()
                            })
                            .child(self.terminal_window(
                                &display_title,
                                &pane_tab.endpoint,
                                &pane_tab.snapshot,
                                Some(pane_tab),
                                Some(*tab_id),
                                None,
                                cx,
                            ))
                            .test_support()
                            .into_any_element(),
                    );
                }
                match self.terminal_layout.split_axis {
                    TerminalSplitAxis::Horizontal => h_flex()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .h_full()
                        .gap(px(1.))
                        .children(panes)
                        .into_any_element(),
                    TerminalSplitAxis::Vertical => v_flex()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .h_full()
                        .gap(px(1.))
                        .children(panes)
                        .into_any_element(),
                }
            } else {
                let display_title = self
                    .terminal_triggers
                    .transient_title(&tab.dom_key())
                    .unwrap_or(&tab.node_name)
                    .to_owned();
                self.terminal_window(
                    &display_title,
                    &tab.endpoint,
                    &tab.snapshot,
                    Some(tab),
                    None,
                    None,
                    cx,
                )
            }
        } else if let Some(node) = selected.as_ref() {
            if !online {
                offline_terminal_gate()
            } else if !node.supports_terminal() {
                self.terminal_protocol_gate(node, cx)
            } else if self.is_runtime_open() {
                self.terminal_ready_panel(node, cx)
            } else {
                let preview_snapshot = if node.protocol == MachineProtocol::Telnet {
                    demo_telnet_snapshot()
                } else {
                    self.terminal_preview.clone()
                };
                self.terminal_window(
                    &node.name,
                    &node.endpoint(),
                    &preview_snapshot,
                    None,
                    None,
                    Some(node.protocol),
                    cx,
                )
            }
        } else {
            offline_terminal_gate()
        };

        let palette = self.terminal_layout.active_palette();
        let background = theme::hex(palette.background);
        let workspace = if self.terminal_layout.tabbar_vertical {
            let tabbar = if self.terminal_layout.tabbar_collapsed {
                self.terminal_tab_bar_collapsed(cx)
            } else {
                self.terminal_tab_bar_vertical(online, cx)
            };
            h_flex()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .h_full()
                .child(tabbar)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .h_full()
                        .overflow_hidden()
                        .child(body),
                )
                .into_any_element()
        } else {
            v_flex()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .h_full()
                .child(self.terminal_tab_bar(online, cx))
                .child(body)
                .into_any_element()
        };

        h_flex()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_hidden()
            .bg(background)
            .child(workspace)
            .child(self.session_rail(cx))
            .into_any_element()
    }

    pub(super) fn terminal_tab_bar(
        &self,
        selected_online: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let can_open = selected_online
            && self
                .model
                .selected()
                .is_some_and(NodeSummary::supports_terminal)
            && (self.is_runtime_open()
                || (matches!(self.binding, RuntimeBinding::Demo)
                    && self
                        .model
                        .selected()
                        .is_some_and(|node| node.protocol == MachineProtocol::Telnet)));
        let mut bar = h_flex()
            .flex_shrink_0()
            .h(px(34.))
            .px(px(8.))
            .items_center()
            .gap(px(4.))
            .bg(theme::terminal_bg())
            .border_b_1()
            .border_color(theme::hairline_soft());
        for tab in &self.terminal_tabs {
            let active = self.active_terminal == Some(tab.id);
            let status = match &tab.status {
                TerminalStatus::Connecting => theme::warning(),
                TerminalStatus::Connected => theme::success(),
                TerminalStatus::Closed => theme::text_faint(),
                TerminalStatus::Failed(_) => theme::danger(),
            };
            let tab_id = tab.id;
            let dom_key = tab.dom_key();
            let display_title = self
                .terminal_triggers
                .transient_title(&dom_key)
                .unwrap_or(&tab.node_name)
                .to_owned();
            let display_title = if tab.kind == TerminalKind::Telnet {
                format!("{display_title} · Telnet")
            } else {
                display_title
            };
            let drag_label = display_title.clone();
            bar = bar.child(
                div()
                    .id(format!("terminal-tab-{dom_key}"))
                    .h(px(26.))
                    .px(px(9.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .rounded(px(7.))
                    .bg(if active {
                        theme::tab_active()
                    } else {
                        theme::transparent()
                    })
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::tab_hover()))
                    .drag_over::<TerminalTabDrag>(move |style, drag, _, _| {
                        if drag.tab_id == tab_id {
                            style
                        } else {
                            style.bg(theme::accent().opacity(0.16))
                        }
                    })
                    .on_drag(
                        TerminalTabDrag {
                            tab_id,
                            label: drag_label,
                        },
                        |drag, _, _, cx| {
                            cx.new(|_| TerminalTabDragPreview {
                                label: drag.label.clone(),
                            })
                        },
                    )
                    .on_drop(cx.listener(move |this, drag: &TerminalTabDrag, _, cx| {
                        this.reorder_terminal_tab(drag.tab_id, Some(tab_id), cx);
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.terminal_tabs.iter().any(|tab| tab.id == tab_id) {
                            this.activate_terminal_tab(tab_id, window, cx);
                        }
                    }))
                    .child(div().size(px(6.)).rounded(px(999.)).bg(status))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(if active {
                                theme::text_strong()
                            } else {
                                theme::text_muted()
                            })
                            .child(display_title),
                    )
                    .child(
                        div()
                            .id(format!("terminal-tab-close-{dom_key}"))
                            .size(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::tab_close_hot()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_terminal_tab(tab_id, cx);
                                cx.stop_propagation();
                            }))
                            .child(theme::icon(IconName::X, 11., theme::text_muted()))
                            .test_support(),
                    )
                    .test_support(),
            );
        }
        bar.child(
            div()
                .id("terminal-tab-drop-end")
                .w(px(14.))
                .h(px(22.))
                .rounded(px(4.))
                .border_1()
                .border_color(theme::hairline_soft())
                .drag_over::<TerminalTabDrag>(|style, _, _, _| {
                    style.bg(theme::accent().opacity(0.16))
                })
                .on_drop(cx.listener(|this, drag: &TerminalTabDrag, _, cx| {
                    this.reorder_terminal_tab(drag.tab_id, None, cx);
                }))
                .test_support(),
        )
        .child(
            div()
                .id("new-terminal-tab")
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|style| style.bg(theme::tab_hover()))
                .when(can_open, |this| {
                    this.on_click(cx.listener(|this, _, window, cx| {
                        this.open_terminal_for_selected(window, cx);
                    }))
                })
                .child(theme::icon(
                    IconName::Plus,
                    14.,
                    if can_open {
                        theme::text_muted()
                    } else {
                        theme::text_faint()
                    },
                ))
                .test_support(),
        )
        .child(
            div()
                .id("new-local-terminal")
                .h(px(26.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|style| style.bg(theme::tab_hover()))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_local_terminal(window, cx);
                }))
                .child(theme::icon(
                    IconName::SquareTerminal,
                    12.,
                    theme::text_muted(),
                ))
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme::text_muted())
                        .child("本地终端"),
                )
                .test_support(),
        )
        .child(div().flex_1())
        .when(
            self.active_terminal.is_some() && self.terminal_tabs.len() > 1,
            |this| {
                this.child(
                    terminal_bar_button(
                        "terminal-tab-move-left",
                        IconName::ChevronLeft,
                        false,
                        theme::text_muted(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(tab_id) = this.active_terminal {
                            this.move_terminal_tab(tab_id, -1, cx);
                        }
                    })),
                )
                .child(
                    terminal_bar_button(
                        "terminal-tab-move-right",
                        IconName::ChevronRight,
                        false,
                        theme::text_muted(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(tab_id) = this.active_terminal {
                            this.move_terminal_tab(tab_id, 1, cx);
                        }
                    })),
                )
            },
        )
        .child(
            terminal_bar_button(
                "terminal-tabbar-vertical",
                IconName::PanelLeft,
                self.terminal_layout.tabbar_vertical,
                theme::accent(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_terminal_tabbar_vertical(cx);
            })),
        )
        .child(
            terminal_bar_button(
                "terminal-split-horizontal",
                IconName::SquareSplitHorizontal,
                self.terminal_layout.split_tabs.len() > 1
                    && self.terminal_layout.split_axis == TerminalSplitAxis::Horizontal,
                theme::accent(),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.split_terminal(TerminalSplitAxis::Horizontal, window, cx);
            })),
        )
        .child(
            terminal_bar_button(
                "terminal-split-vertical",
                IconName::SquareSplitVertical,
                self.terminal_layout.split_tabs.len() > 1
                    && self.terminal_layout.split_axis == TerminalSplitAxis::Vertical,
                theme::accent(),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.split_terminal(TerminalSplitAxis::Vertical, window, cx);
            })),
        )
        .when(self.terminal_layout.split_tabs.len() > 1, |this| {
            this.child(
                terminal_bar_button(
                    "terminal-split-close",
                    IconName::PanelTop,
                    false,
                    theme::text_muted(),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_terminal_split(cx);
                })),
            )
        })
        .child(
            terminal_bar_button(
                "terminal-broadcast-toggle",
                IconName::Radio,
                self.terminal_layout.broadcast_input,
                theme::warning(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_terminal_broadcast(cx);
            })),
        )
        .when_some(self.active_terminal, |this, tab_id| {
            let recording = self.terminal_layout.recordings.contains_key(&tab_id);
            this.child(
                terminal_bar_button(
                    "terminal-recording-toggle",
                    IconName::Circle,
                    recording,
                    theme::danger(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_terminal_recording(tab_id, cx);
                })),
            )
        })
        .child(
            terminal_bar_button(
                "terminal-recording-replay",
                IconName::Play,
                self.terminal_layout.replay.is_some(),
                theme::accent(),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_terminal_replay_dialog(window, cx);
            })),
        )
        .child(
            div()
                .id("terminal-triggers-open")
                .h(px(26.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme::hairline_soft())
                .cursor_pointer()
                .hover(|style| style.bg(theme::tab_hover()))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_terminal_triggers(window, cx);
                }))
                .child(theme::icon(IconName::Zap, 12., theme::text_muted()))
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme::text_muted())
                        .child("输出触发器"),
                )
                .test_support(),
        )
        .into_any_element()
    }

    pub(super) fn terminal_tab_bar_vertical(
        &self,
        selected_online: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let can_open = selected_online
            && self
                .model
                .selected()
                .is_some_and(NodeSummary::supports_terminal)
            && (self.is_runtime_open()
                || (matches!(self.binding, RuntimeBinding::Demo)
                    && self
                        .model
                        .selected()
                        .is_some_and(|node| node.protocol == MachineProtocol::Telnet)));
        let background = theme::hex(self.terminal_layout.active_palette().background);
        let mut tabs = v_flex()
            .id("terminal-tab-list")
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .overflow_y_scroll()
            .p(px(6.))
            .gap(px(3.));
        for tab in &self.terminal_tabs {
            let active = self.active_terminal == Some(tab.id);
            let status = match &tab.status {
                TerminalStatus::Connecting => theme::warning(),
                TerminalStatus::Connected => theme::success(),
                TerminalStatus::Closed => theme::text_faint(),
                TerminalStatus::Failed(_) => theme::danger(),
            };
            let tab_id = tab.id;
            let dom_key = tab.dom_key();
            let display_title = self
                .terminal_triggers
                .transient_title(&dom_key)
                .unwrap_or(&tab.node_name)
                .to_owned();
            let display_title = if tab.kind == TerminalKind::Telnet {
                format!("{display_title} · Telnet")
            } else {
                display_title
            };
            let drag_label = display_title.clone();
            tabs = tabs.child(
                h_flex()
                    .id(format!("terminal-tab-{dom_key}"))
                    .w_full()
                    .min_h(px(30.))
                    .px(px(7.))
                    .gap(px(6.))
                    .items_center()
                    .rounded(px(7.))
                    .bg(if active {
                        theme::tab_active()
                    } else {
                        theme::transparent()
                    })
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::tab_hover()))
                    .drag_over::<TerminalTabDrag>(move |style, drag, _, _| {
                        if drag.tab_id == tab_id {
                            style
                        } else {
                            style.bg(theme::accent().opacity(0.16))
                        }
                    })
                    .on_drag(
                        TerminalTabDrag {
                            tab_id,
                            label: drag_label,
                        },
                        |drag, _, _, cx| {
                            cx.new(|_| TerminalTabDragPreview {
                                label: drag.label.clone(),
                            })
                        },
                    )
                    .on_drop(cx.listener(move |this, drag: &TerminalTabDrag, _, cx| {
                        this.reorder_terminal_tab(drag.tab_id, Some(tab_id), cx);
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate_terminal_tab(tab_id, window, cx);
                    }))
                    .child(
                        div()
                            .size(px(6.))
                            .rounded(px(999.))
                            .flex_shrink_0()
                            .bg(status),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(11.5))
                            .text_color(if active {
                                theme::text_strong()
                            } else {
                                theme::text_muted()
                            })
                            .child(display_title),
                    )
                    .child(
                        div()
                            .id(format!("terminal-tab-close-{dom_key}"))
                            .size(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::tab_close_hot()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_terminal_tab(tab_id, cx);
                                cx.stop_propagation();
                            }))
                            .child(theme::icon(IconName::X, 11., theme::text_muted()))
                            .test_support(),
                    )
                    .test_support(),
            );
        }
        tabs = tabs.child(
            h_flex()
                .id("terminal-tab-drop-end")
                .w_full()
                .h(px(24.))
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .border_1()
                .border_dashed()
                .border_color(theme::hairline_soft())
                .text_size(px(9.5))
                .text_color(theme::text_faint())
                .child("拖到末尾")
                .drag_over::<TerminalTabDrag>(|style, _, _, _| {
                    style.bg(theme::accent().opacity(0.14))
                })
                .on_drop(cx.listener(|this, drag: &TerminalTabDrag, _, cx| {
                    this.reorder_terminal_tab(drag.tab_id, None, cx);
                }))
                .test_support(),
        );
        let active_tab = self.active_terminal;
        let recording =
            active_tab.is_some_and(|tab_id| self.terminal_layout.recordings.contains_key(&tab_id));
        v_flex()
            .id("terminal-vertical-tabbar")
            .w(px(204.))
            .h_full()
            .flex_shrink_0()
            .bg(background)
            .border_r_1()
            .border_color(theme::hairline_soft())
            .child(
                h_flex()
                    .h(px(34.))
                    .flex_shrink_0()
                    .px(px(8.))
                    .items_center()
                    .gap(px(5.))
                    .border_b_1()
                    .border_color(theme::hairline_soft())
                    .child(theme::icon(
                        IconName::SquareTerminal,
                        13.,
                        theme::text_muted(),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.5))
                            .font_medium()
                            .text_color(theme::text_body())
                            .child(format!("终端标签 {}", self.terminal_tabs.len())),
                    )
                    .child(
                        terminal_bar_button(
                            "terminal-tabbar-collapse",
                            IconName::PanelLeftClose,
                            false,
                            theme::text_muted(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_terminal_tabbar_collapsed(cx);
                        })),
                    )
                    .child(
                        terminal_bar_button(
                            "terminal-tabbar-vertical",
                            IconName::PanelTop,
                            true,
                            theme::accent(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_terminal_tabbar_vertical(cx);
                        })),
                    ),
            )
            .child(tabs.test_support())
            .child(
                v_flex()
                    .w_full()
                    .flex_shrink_0()
                    .gap(px(5.))
                    .p(px(6.))
                    .border_t_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(4.))
                            .flex_wrap()
                            .child(
                                terminal_bar_button(
                                    "new-terminal-tab",
                                    IconName::Plus,
                                    false,
                                    if can_open {
                                        theme::text_muted()
                                    } else {
                                        theme::text_faint()
                                    },
                                )
                                .when(can_open, |button| {
                                    button.on_click(cx.listener(|this, _, window, cx| {
                                        this.open_terminal_for_selected(window, cx);
                                    }))
                                }),
                            )
                            .child(
                                terminal_bar_button(
                                    "new-local-terminal",
                                    IconName::SquareTerminal,
                                    false,
                                    theme::text_muted(),
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.open_local_terminal(window, cx);
                                    },
                                )),
                            )
                            .child(
                                terminal_bar_button(
                                    "terminal-split-horizontal",
                                    IconName::SquareSplitHorizontal,
                                    self.terminal_layout.split_tabs.len() > 1
                                        && self.terminal_layout.split_axis
                                            == TerminalSplitAxis::Horizontal,
                                    theme::accent(),
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.split_terminal(
                                            TerminalSplitAxis::Horizontal,
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                            )
                            .child(
                                terminal_bar_button(
                                    "terminal-split-vertical",
                                    IconName::SquareSplitVertical,
                                    self.terminal_layout.split_tabs.len() > 1
                                        && self.terminal_layout.split_axis
                                            == TerminalSplitAxis::Vertical,
                                    theme::accent(),
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.split_terminal(
                                            TerminalSplitAxis::Vertical,
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                            )
                            .when(self.terminal_layout.split_tabs.len() > 1, |this| {
                                this.child(
                                    terminal_bar_button(
                                        "terminal-split-close",
                                        IconName::PanelTop,
                                        false,
                                        theme::text_muted(),
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.close_terminal_split(cx);
                                        },
                                    )),
                                )
                            })
                            .child(
                                terminal_bar_button(
                                    "terminal-broadcast-toggle",
                                    IconName::Radio,
                                    self.terminal_layout.broadcast_input,
                                    theme::warning(),
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.toggle_terminal_broadcast(cx);
                                    },
                                )),
                            )
                            .when_some(active_tab, |this, tab_id| {
                                this.child(
                                    terminal_bar_button(
                                        "terminal-recording-toggle",
                                        IconName::Circle,
                                        recording,
                                        theme::danger(),
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.toggle_terminal_recording(tab_id, cx);
                                        },
                                    )),
                                )
                            })
                            .child(
                                terminal_bar_button(
                                    "terminal-recording-replay",
                                    IconName::Play,
                                    self.terminal_layout.replay.is_some(),
                                    theme::accent(),
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.open_terminal_replay_dialog(window, cx);
                                    },
                                )),
                            )
                            .when(self.terminal_tabs.len() > 1, |this| {
                                this.child(
                                    terminal_bar_button(
                                        "terminal-tab-move-left",
                                        IconName::ChevronLeft,
                                        false,
                                        theme::text_muted(),
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            if let Some(tab_id) = this.active_terminal {
                                                this.move_terminal_tab(tab_id, -1, cx);
                                            }
                                        },
                                    )),
                                )
                                .child(
                                    terminal_bar_button(
                                        "terminal-tab-move-right",
                                        IconName::ChevronRight,
                                        false,
                                        theme::text_muted(),
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            if let Some(tab_id) = this.active_terminal {
                                                this.move_terminal_tab(tab_id, 1, cx);
                                            }
                                        },
                                    )),
                                )
                            }),
                    )
                    .child(
                        h_flex().w_full().items_center().gap(px(5.)).child(
                            div()
                                .id("terminal-triggers-open")
                                .h(px(26.))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(theme::hairline_soft())
                                .cursor_pointer()
                                .hover(|style| style.bg(theme::tab_hover()))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_terminal_triggers(window, cx);
                                }))
                                .child(theme::icon(IconName::Zap, 12., theme::text_muted()))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme::text_muted())
                                        .child("输出触发器"),
                                )
                                .test_support(),
                        ),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn terminal_tab_bar_collapsed(&self, cx: &mut Context<Self>) -> AnyElement {
        let background = theme::hex(self.terminal_layout.active_palette().background);
        v_flex()
            .id("terminal-tabbar-collapsed")
            .w(px(34.))
            .h_full()
            .flex_shrink_0()
            .items_center()
            .gap(px(8.))
            .py(px(7.))
            .bg(background)
            .border_r_1()
            .border_color(theme::hairline_soft())
            .child(
                terminal_bar_button(
                    "terminal-tabbar-expand",
                    IconName::PanelLeftOpen,
                    true,
                    theme::accent(),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_terminal_tabbar_collapsed(cx);
                })),
            )
            .children(self.terminal_tabs.iter().map(|tab| {
                let tab_id = tab.id;
                let active = self.active_terminal == Some(tab_id);
                let status = match &tab.status {
                    TerminalStatus::Connecting => theme::warning(),
                    TerminalStatus::Connected => theme::success(),
                    TerminalStatus::Closed => theme::text_faint(),
                    TerminalStatus::Failed(_) => theme::danger(),
                };
                div()
                    .id(format!("terminal-tab-dot-{}", tab.dom_key()))
                    .size(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .bg(if active {
                        theme::tab_active()
                    } else {
                        theme::transparent()
                    })
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::tab_hover()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate_terminal_tab(tab_id, window, cx);
                    }))
                    .child(div().size(px(7.)).rounded(px(999.)).bg(status))
                    .test_support()
                    .into_any_element()
            }))
            .test_support()
            .into_any_element()
    }

    pub(super) fn terminal_protocol_gate(
        &self,
        node: &NodeSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .id("terminal-protocol-gate")
            .flex_1()
            .min_h_0()
            .w_full()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .bg(theme::terminal_bg())
            .child(icon_tile(IconName::FolderOpen, theme::warning(), 48.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_semibold()
                    .text_color(theme::text_strong())
                    .child(format!("{} 不支持终端", node.protocol.label())),
            )
            .child(
                div()
                    .max_w(px(440.))
                    .text_center()
                    .text_size(px(12.))
                    .text_color(theme::text_muted())
                    .child(format!(
                        "{}{} 节点只能通过文件工作台浏览和传输文件，不会尝试 SSH 连接或主机密钥探测。",
                        node.name,
                        node.protocol.label()
                    )),
            )
            .child(
                Button::new("terminal-open-files")
                    .primary()
                    .h(px(34.))
                    .px(px(14.))
                    .rounded(px(8.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.select_section(AppSection::Files);
                        this.open_files_for_selected(cx);
                        cx.notify();
                    }))
                    .label("打开文件工作台"),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme::text_faint())
                    .child("其他 SSH 功能（浏览器、远程桌面、系统中心）同样不适用于此协议。"),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn terminal_ready_panel(
        &self,
        node: &NodeSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let description = match node.protocol {
            MachineProtocol::Telnet => {
                "将通过 Telnet 建立交互文本会话；协议不加密，登录提示出现后可直接输入，输入不会写入应用日志。Telnet 不提供 OSC 命令块或触发器集成。"
            }
            MachineProtocol::Ssh => {
                "将通过已固定的主机指纹建立 SSH PTY 会话。连接后点击终端即可输入，支持方向键、Tab、Ctrl 组合键与粘贴。"
            }
            MachineProtocol::Ftp | MachineProtocol::Ftps => "",
        };
        let start_label = match node.protocol {
            MachineProtocol::Telnet => "启动 Telnet 会话",
            MachineProtocol::Ssh => "启动 SSH 会话",
            MachineProtocol::Ftp | MachineProtocol::Ftps => "不支持终端",
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(theme::terminal_bg())
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(icon_tile(IconName::SquareTerminal, theme::text_muted(), 48.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_semibold()
                    .text_color(theme::text_strong())
                    .child(format!("连接 {}", node.name)),
            )
            .child(
                div()
                    .max_w(px(430.))
                    .text_center()
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child(description),
            )
            .when(node.protocol == MachineProtocol::Telnet, |this| {
                this.child(
                    div()
                        .id("telnet-security-notice")
                        .max_w(px(500.))
                        .child(notice_banner(
                            theme::warning(),
                            IconName::CircleAlert,
                            "安全边界：Telnet 以明文传输用户名、密码和会话内容；仅在受信任网络使用，敏感输入不会写入应用会话日志。",
                        ))
                        .test_support(),
                )
            })
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        Button::new("start-terminal-session")
                            .primary()
                            .h(px(36.))
                            .px(px(16.))
                            .rounded(px(9.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_terminal_for_selected(window, cx);
                            }))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(theme::icon(
                                        IconName::SquareTerminal,
                                        14.,
                                        theme::primary_ink(),
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_semibold()
                                            .text_color(theme::primary_ink())
                                            .child(start_label),
                                    ),
                            ),
                    )
                    .child(
                        Button::new("start-local-terminal")
                            .outline()
                            .h(px(36.))
                            .px(px(16.))
                            .rounded(px(9.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_local_terminal(window, cx);
                            }))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(theme::icon(
                                        IconName::SquareTerminal,
                                        14.,
                                        theme::text_body(),
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_semibold()
                                            .text_color(theme::text_body())
                                            .child("启动本地终端"),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn toggle_terminal_command_drawer(
        &mut self,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.terminal_tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        if self.terminal_tabs[index].kind == TerminalKind::Telnet {
            self.terminal_tabs[index].command_drawer_open = false;
            self.model.activity = "Telnet 不提供 Shell/OSC 命令块集成，历史抽屉已禁用".to_owned();
            cx.notify();
            return;
        }
        let opening = !self.terminal_tabs[index].command_drawer_open;
        self.terminal_tabs[index].command_drawer_open = opening;
        if opening {
            let live_ids = self
                .terminal_tabs
                .iter()
                .map(|tab| tab.id)
                .collect::<Vec<_>>();
            self.terminal_layout
                .command_suggestions
                .retain(|id, _| live_ids.contains(id));
            self.terminal_layout
                .command_suggestions
                .entry(tab_id)
                .or_insert_with(|| {
                    let input =
                        cx.new(|cx| InputState::new(window, cx).placeholder("模糊搜索历史命令…"));
                    let subscription =
                        cx.subscribe(&input, move |this, _, event: &InputEvent, cx| {
                            if matches!(event, InputEvent::Change) {
                                if let Some(suggestion) =
                                    this.terminal_layout.command_suggestions.get_mut(&tab_id)
                                {
                                    suggestion.selected = 0;
                                    suggestion.notice = None;
                                }
                                cx.notify();
                            }
                        });
                    input.update(cx, |state, cx| {
                        state.set_value("", window, cx);
                        state.focus(window, cx);
                    });
                    TerminalCommandSuggestionUi {
                        input,
                        _subscription: subscription,
                        selected: 0,
                        notice: None,
                    }
                });
        } else {
            self.terminal_layout.command_suggestions.remove(&tab_id);
            if let Some(focus) = self.terminal_tabs.get(index).map(|tab| tab.focus.clone()) {
                window.focus(&focus, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_terminal_history_pause(
        &mut self,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (session_id, paused, message) = {
            let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
                return;
            };
            let (paused, message) = if live.emulator.history_paused() {
                live.emulator.set_sensitive_prompt(false);
                live.sensitive_prompt_active = false;
                (live.auth_prompt.is_some(), "已恢复命令历史记录")
            } else {
                live.emulator.set_sensitive_prompt(true);
                live.sensitive_prompt_active = false;
                (true, "已暂停命令历史记录（敏感提示期间不记录）")
            };
            (live.dom_key(), paused, message)
        };
        self.terminal_triggers
            .engine
            .set_sensitive_prompt(&session_id, paused);
        if let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) {
            live.snapshot = live.emulator.snapshot();
        }
        if let Some(suggestion) = self.terminal_layout.command_suggestions.get_mut(&tab_id) {
            suggestion.input.update(cx, |state, cx| {
                state.set_value("", window, cx);
                if !paused {
                    state.focus(window, cx);
                }
            });
            suggestion.selected = 0;
            suggestion.notice = None;
        }
        self.model.activity = message.to_owned();
        cx.notify();
    }

    pub(super) fn rerun_latest_terminal_command(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        if live.kind == TerminalKind::Telnet {
            self.model.activity =
                "Telnet 没有 OSC 命令块集成，不能重跑命令块；请直接使用终端输入".to_owned();
            cx.notify();
            return;
        }
        let outcome = rerun_latest_command_in_tab(live);
        self.model.activity = match outcome {
            Ok(()) => "已重跑最近命令块".to_owned(),
            Err(message) => message.to_owned(),
        };
        cx.notify();
    }

    fn selected_terminal_command_suggestion(
        &self,
        tab_id: u64,
        cx: &App,
    ) -> Option<TerminalCommandSuggestion> {
        let suggestion = self.terminal_layout.command_suggestions.get(&tab_id)?;
        let query = suggestion.input.read(cx).value().to_string();
        let suggestions = self.terminal_command_suggestions(tab_id, &query);
        suggestions
            .get(suggestion.selected.min(suggestions.len().saturating_sub(1)))
            .cloned()
    }

    fn terminal_command_suggestions(
        &self,
        tab_id: u64,
        query: &str,
    ) -> Vec<TerminalCommandSuggestion> {
        let Some(live) = self.terminal_tabs.iter().find(|tab| tab.id == tab_id) else {
            return Vec::new();
        };
        if terminal_command_history_sensitive(live) {
            return Vec::new();
        }
        fuzzy_terminal_command_suggestions(&live.snapshot.command_blocks, query)
    }

    pub(super) fn move_terminal_command_suggestion(
        &mut self,
        tab_id: u64,
        delta: i32,
        cx: &mut Context<Self>,
    ) {
        let Some(suggestion) = self.terminal_layout.command_suggestions.get(&tab_id) else {
            return;
        };
        let query = suggestion.input.read(cx).value().to_string();
        let current = suggestion.selected;
        let count = self.terminal_command_suggestions(tab_id, &query).len();
        if count == 0 {
            return;
        }
        let next = if delta >= 0 {
            (current + 1) % count
        } else if current == 0 {
            count - 1
        } else {
            (current - 1).min(count - 1)
        };
        if let Some(suggestion) = self.terminal_layout.command_suggestions.get_mut(&tab_id) {
            suggestion.selected = next;
            suggestion.notice = None;
        }
        cx.notify();
    }

    pub(super) fn fill_selected_terminal_command_suggestion(
        &mut self,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(suggestion) = self.selected_terminal_command_suggestion(tab_id, cx) else {
            return false;
        };
        let Some(ui) = self.terminal_layout.command_suggestions.get(&tab_id) else {
            return false;
        };
        let input = ui.input.clone();
        input.update(cx, |state, cx| {
            state.set_value(suggestion.command.clone(), window, cx);
            state.focus(window, cx);
        });
        if let Some(ui) = self.terminal_layout.command_suggestions.get_mut(&tab_id) {
            ui.selected = 0;
            ui.notice = Some(
                "已填入历史搜索框；不会修改远端 Shell 输入缓冲。按 Enter 才会重跑。".to_owned(),
            );
        }
        self.model.activity = "已将历史命令填入抽屉搜索框（未写入 Shell 输入缓冲）".to_owned();
        cx.notify();
        true
    }

    pub(super) fn fill_terminal_command_suggestion(
        &mut self,
        tab_id: u64,
        block_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(command) = self.terminal_tabs.iter().find_map(|tab| {
            (tab.id == tab_id)
                .then(|| {
                    tab.snapshot
                        .command_blocks
                        .iter()
                        .find(|block| block.id == block_id)
                        .map(|block| block.command.trim().to_owned())
                })
                .flatten()
        }) else {
            return;
        };
        let Some(ui) = self.terminal_layout.command_suggestions.get(&tab_id) else {
            return;
        };
        let input = ui.input.clone();
        input.update(cx, |state, cx| {
            state.set_value(command, window, cx);
            state.focus(window, cx);
        });
        if let Some(ui) = self.terminal_layout.command_suggestions.get_mut(&tab_id) {
            ui.selected = 0;
            ui.notice = Some(
                "已填入历史搜索框；不会修改远端 Shell 输入缓冲。按 Enter 才会重跑。".to_owned(),
            );
        }
        cx.notify();
    }

    pub(super) fn run_terminal_command_suggestion(
        &mut self,
        tab_id: u64,
        block_id: u64,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return false;
        };
        let outcome = rerun_history_command_in_tab(live, block_id);
        let (notice, activity) = match outcome {
            Ok(command) => (
                format!("已重跑历史命令：{}", command_preview(&command, 80)),
                "已重跑所选历史命令".to_owned(),
            ),
            Err(message) => (message.to_owned(), message.to_owned()),
        };
        if let Some(ui) = self.terminal_layout.command_suggestions.get_mut(&tab_id) {
            ui.notice = Some(notice);
        }
        self.model.activity = activity;
        cx.notify();
        true
    }

    pub(super) fn run_selected_terminal_command_suggestion(
        &mut self,
        tab_id: u64,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(suggestion) = self.selected_terminal_command_suggestion(tab_id, cx) else {
            return false;
        };
        self.run_terminal_command_suggestion(tab_id, suggestion.block_id, cx)
    }

    pub(super) fn activate_terminal_cwd(
        &mut self,
        tab_id: u64,
        cwd: String,
        cx: &mut Context<Self>,
    ) {
        let Some((kind, node_id)) = self
            .terminal_tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| (tab.kind, tab.node_id.clone()))
        else {
            return;
        };
        if kind == TerminalKind::Local {
            cx.write_to_clipboard(ClipboardItem::new_string(cwd.clone()));
            self.model.activity = format!("已复制本地终端目录：{cwd}");
            cx.notify();
            return;
        }
        if kind == TerminalKind::Telnet {
            self.model.activity =
                "Telnet 不提供 OSC 7 目录集成，无法直接打开远端文件工作台".to_owned();
            cx.notify();
            return;
        }
        if self
            .file_editor
            .as_ref()
            .is_some_and(|editor| editor.input.read(cx).value() != editor.original)
        {
            self.model.activity = "当前文件有未保存修改，请先保存或关闭编辑器。".to_owned();
            cx.notify();
            return;
        }
        let Some(index) = self.model.nodes.iter().position(|node| node.id == node_id) else {
            self.model.activity = "节点已从工作区删除，无法打开文件工作台".to_owned();
            cx.notify();
            return;
        };
        let node = self.model.nodes[index].clone();
        if !node.is_online() {
            self.model.activity = format!("{} 当前离线，无法通过 SSH 打开文件工作台", node.name);
            cx.notify();
            return;
        }
        if !self.is_runtime_open() {
            self.model.activity = "当前工作区未打开，无法读取远端目录".to_owned();
            cx.notify();
            return;
        }
        let needs_reset = self
            .file_browser
            .as_ref()
            .is_none_or(|browser| browser.node_id != node.id);
        if needs_reset {
            if let Some(previous) = self.file_browser.as_mut() {
                for task in &previous.uploads {
                    if matches!(
                        task.status,
                        UploadTaskStatus::Uploading | UploadTaskStatus::Queued
                    ) {
                        task.cancel.cancel();
                    }
                }
            }
            if self
                .file_editor
                .as_ref()
                .is_some_and(|editor| editor.node_id != node.id)
            {
                self.file_editor = None;
            }
            if self
                .hex_viewer
                .as_ref()
                .is_some_and(|viewer| viewer.node_id != node.id)
            {
                self.hex_viewer = None;
            }
            self.file_browser = Some(FileBrowser {
                node_id: node.id.clone(),
                node_name: node.name.clone(),
                protocol: node.protocol,
                path: cwd.clone(),
                parent: None,
                entries: Vec::new(),
                loading: true,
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
        } else if let Some(browser) = self.file_browser.as_mut() {
            browser.path = cwd.clone();
            browser.parent = None;
            browser.loading = true;
            browser.error = None;
            browser.status = None;
            browser.file_action = None;
        }
        self.model.select_node(index);
        self.model.select_section(AppSection::Files);
        self.file_tools_dialog = None;
        self.model.activity = format!("正在打开 {} 的目录 {}…", node.name, cwd);
        self.load_files_directory(node.id.clone(), cwd, cx);
        cx.notify();
    }

    pub(super) fn open_local_terminal_cwd(&mut self, cwd: &str, cx: &mut Context<Self>) {
        match open_with_default_app(std::path::Path::new(cwd)) {
            Ok(()) => {
                self.model.activity = format!("已在本机打开目录：{cwd}");
            }
            Err(error) => {
                self.model.activity = format!("无法打开本地目录 ({}): {error}", error.code());
            }
        }
        cx.notify();
    }

    fn terminal_context_menu(
        &self,
        menu: TerminalContextMenu,
        pane_tab_id: Option<u64>,
        screen_text: &str,
        live: Option<&LiveTerminal>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab_id = menu.tab_id;
        let has_selection = live.is_some_and(|live| live.selection.is_some());
        let can_paste = live.is_some_and(|live| {
            live.auth_prompt.is_none()
                && matches!(
                    live.status,
                    TerminalStatus::Connected | TerminalStatus::Connecting
                )
        });
        let can_select_all =
            live.is_some_and(|live| live.snapshot.size.rows > 0 && live.snapshot.size.cols > 0);
        let screen_copy = screen_text.to_owned();
        let copy_screen_chars = screen_copy.chars().count();
        v_flex()
            .id(terminal_pane_element_id(
                "terminal-context-menu",
                pane_tab_id,
            ))
            .absolute()
            .left(px(menu.x))
            .top(px(menu.y))
            .w(px(220.))
            .p(px(5.))
            .gap(px(2.))
            .rounded(px(9.))
            .border_1()
            .border_color(theme::window_stroke())
            .bg(theme::surface_raised())
            .shadow(vec![
                gpui::BoxShadow::new(px(0.), px(8.), theme::hex(0x00000066)).blur_radius(px(22.)),
            ])
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(
                div()
                    .id(terminal_pane_element_id(
                        "terminal-context-copy-selection",
                        pane_tab_id,
                    ))
                    .h(px(30.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .when(has_selection, |this| {
                        this.cursor_pointer()
                            .hover(|style| style.bg(theme::surface_inset()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.terminal_layout.context_menu = None;
                                this.copy_terminal_selection(cx);
                                cx.notify();
                            }))
                    })
                    .child(theme::icon(
                        IconName::Copy,
                        13.,
                        if has_selection {
                            theme::text_body()
                        } else {
                            theme::text_faint()
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(if has_selection {
                                theme::text_body()
                            } else {
                                theme::text_faint()
                            })
                            .child("复制选区"),
                    )
                    .test_support(),
            )
            .child(
                div()
                    .id(terminal_pane_element_id(
                        "terminal-context-copy-screen",
                        pane_tab_id,
                    ))
                    .h(px(30.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::surface_inset()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.terminal_layout.context_menu = None;
                        cx.write_to_clipboard(ClipboardItem::new_string(screen_copy.clone()));
                        this.model.activity = format!("已复制终端屏幕（{copy_screen_chars} 字符）");
                        cx.notify();
                    }))
                    .child(theme::icon(
                        IconName::ClipboardCopy,
                        13.,
                        theme::text_body(),
                    ))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text_body())
                            .child("复制整屏"),
                    )
                    .test_support(),
            )
            .child(
                div()
                    .id(terminal_pane_element_id(
                        "terminal-context-paste",
                        pane_tab_id,
                    ))
                    .h(px(30.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .when(can_paste, |this| {
                        this.cursor_pointer()
                            .hover(|style| style.bg(theme::surface_inset()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.paste_terminal_from_context_menu(tab_id, window, cx);
                            }))
                    })
                    .child(theme::icon(
                        IconName::ClipboardPaste,
                        13.,
                        if can_paste {
                            theme::text_body()
                        } else {
                            theme::text_faint()
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(if can_paste {
                                theme::text_body()
                            } else {
                                theme::text_faint()
                            })
                            .child("粘贴"),
                    )
                    .test_support(),
            )
            .child(
                div()
                    .id(terminal_pane_element_id(
                        "terminal-context-select-all",
                        pane_tab_id,
                    ))
                    .h(px(30.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .when(can_select_all, |this| {
                        this.cursor_pointer()
                            .hover(|style| style.bg(theme::surface_inset()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_all_terminal_text(tab_id, cx);
                            }))
                    })
                    .child(theme::icon(
                        IconName::List,
                        13.,
                        if can_select_all {
                            theme::text_body()
                        } else {
                            theme::text_faint()
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(if can_select_all {
                                theme::text_body()
                            } else {
                                theme::text_faint()
                            })
                            .child("全选当前屏幕"),
                    )
                    .test_support(),
            )
            .child(div().h(px(1.)).mx(px(5.)).bg(theme::hairline_soft()))
            .child(
                div()
                    .id(terminal_pane_element_id(
                        "terminal-context-search",
                        pane_tab_id,
                    ))
                    .h(px(30.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::surface_inset()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.terminal_layout.context_menu = None;
                        this.toggle_terminal_search(tab_id, window, cx);
                    }))
                    .child(theme::icon(IconName::Search, 13., theme::text_body()))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text_body())
                            .child("搜索回滚历史"),
                    )
                    .test_support(),
            )
            .child(
                div()
                    .id(terminal_pane_element_id(
                        "terminal-context-scroll-bottom",
                        pane_tab_id,
                    ))
                    .h(px(30.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::surface_inset()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.terminal_layout.context_menu = None;
                        this.scroll_active_terminal_to_bottom(cx);
                    }))
                    .child(theme::icon(IconName::ArrowDown, 13., theme::text_body()))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text_body())
                            .child("回到最新输出"),
                    )
                    .test_support(),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn terminal_command_drawer(
        &self,
        live: &LiveTerminal,
        pane_tab_id: Option<u64>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab_id = live.id;
        let paused = terminal_command_history_sensitive(live);
        let blocks = &live.snapshot.command_blocks;
        let active = live.snapshot.active_command_block.as_ref().filter(|block| {
            block.status != CommandBlockStatus::Prompt
                || !block.command.is_empty()
                || !block.output.is_empty()
        });
        let latest = blocks
            .iter()
            .rev()
            .find(|block| !block.command.trim().is_empty());
        let can_rerun = latest.is_some_and(|block| !block.command_truncated);
        let mut list = v_flex()
            .id(terminal_pane_element_id(
                "terminal-command-list",
                pane_tab_id,
            ))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(10.))
            .gap(px(8.));
        if let Some(block) = active {
            list = list.child(terminal_command_block_card(block, true, pane_tab_id, cx));
        }
        for block in blocks.iter().rev() {
            list = list.child(terminal_command_block_card(block, false, pane_tab_id, cx));
        }
        if active.is_none() && blocks.is_empty() {
            list = list.child(
                v_flex()
                    .id(terminal_pane_element_id(
                        "terminal-command-empty",
                        pane_tab_id,
                    ))
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .py(px(28.))
                    .child(theme::icon(IconName::Clock, 24., theme::text_faint()))
                    .child(
                        div()
                            .text_center()
                            .text_size(px(11.5))
                            .text_color(theme::text_muted())
                            .child("尚未捕获到命令块，加载 Shell 集成后会自动记录。"),
                    ),
            );
        }
        let latest_summary = latest.map_or_else(
            || "暂无最近命令".to_owned(),
            |block| format!("最近 · {}", command_preview(&block.command, 72)),
        );
        let rerun_label = if latest.is_some_and(|block| block.command_truncated) {
            "最近命令已截断，无法安全重跑"
        } else if latest.is_some() {
            "重跑最近命令"
        } else {
            "暂无可重跑命令"
        };
        let suggestion_ui = self.terminal_layout.command_suggestions.get(&tab_id);
        let query = suggestion_ui
            .map(|ui| ui.input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        let query_too_long = query.chars().count() > MAX_COMMAND_QUERY_CHARS;
        let suggestions = if paused || query.is_empty() || query_too_long {
            Vec::new()
        } else {
            self.terminal_command_suggestions(tab_id, &query)
        };
        let selected = suggestion_ui
            .map(|ui| ui.selected.min(suggestions.len().saturating_sub(1)))
            .unwrap_or(0);
        let suggestion_notice = suggestion_ui.and_then(|ui| ui.notice.clone());
        let suggestion_panel = if paused {
            div()
                .id(terminal_pane_element_id(
                    "terminal-command-suggestions-hidden",
                    pane_tab_id,
                ))
                .mx(px(10.))
                .mt(px(8.))
                .px(px(9.))
                .py(px(7.))
                .rounded(px(7.))
                .bg(theme::warning().opacity(0.10))
                .border_1()
                .border_color(theme::warning().opacity(0.22))
                .text_size(px(10.))
                .text_color(theme::warning())
                .child("敏感暂停期间已隐藏模糊搜索与历史建议；不会暴露查询内容或新增命令。")
                .test_support()
                .into_any_element()
        } else if let Some(suggestion) = suggestion_ui {
            let input_id =
                terminal_pane_element_id("terminal-command-suggestion-input", pane_tab_id);
            let suggestions_id =
                terminal_pane_element_id("terminal-command-suggestions", pane_tab_id);
            let input_entity = suggestion.input.clone();
            let capture = cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.to_ascii_lowercase();
                let modifiers = event.keystroke.modifiers;
                let plain = !modifiers.control && !modifiers.alt && !modifiers.platform;
                match key.as_str() {
                    "down" if plain => {
                        this.move_terminal_command_suggestion(tab_id, 1, cx);
                        cx.stop_propagation();
                    }
                    "up" if plain => {
                        this.move_terminal_command_suggestion(tab_id, -1, cx);
                        cx.stop_propagation();
                    }
                    "enter"
                        if (modifiers.control || modifiers.platform)
                            && !modifiers.alt
                            && !modifiers.shift =>
                    {
                        if this.fill_selected_terminal_command_suggestion(tab_id, window, cx) {
                            cx.stop_propagation();
                        }
                    }
                    "enter" if plain && !modifiers.shift => {
                        if this.run_selected_terminal_command_suggestion(tab_id, cx) {
                            cx.stop_propagation();
                        }
                    }
                    "escape" => {
                        let input = this
                            .terminal_layout
                            .command_suggestions
                            .get(&tab_id)
                            .map(|ui| ui.input.clone());
                        let has_query = input
                            .as_ref()
                            .is_some_and(|input| !input.read(cx).value().trim().is_empty());
                        if let Some(input) = input
                            && has_query
                        {
                            input.update(cx, |state, cx| {
                                state.set_value("", window, cx);
                            });
                            if let Some(ui) =
                                this.terminal_layout.command_suggestions.get_mut(&tab_id)
                            {
                                ui.selected = 0;
                                ui.notice = None;
                            }
                            cx.notify();
                        } else {
                            this.toggle_terminal_command_drawer(tab_id, window, cx);
                        }
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            });
            let rows = suggestions
                .iter()
                .enumerate()
                .map(|(index, suggestion)| {
                    let active = index == selected;
                    let (status_label, status_tone) = command_status_style(suggestion.status);
                    let row_id = terminal_pane_element_id(
                        &format!("terminal-command-suggestion-{}", suggestion.block_id),
                        pane_tab_id,
                    );
                    let fill_id = terminal_pane_element_id(
                        &format!("terminal-command-suggestion-fill-{}", suggestion.block_id),
                        pane_tab_id,
                    );
                    let run_id = terminal_pane_element_id(
                        &format!("terminal-command-suggestion-run-{}", suggestion.block_id),
                        pane_tab_id,
                    );
                    let fill_block = suggestion.block_id;
                    let run_block = suggestion.block_id;
                    v_flex()
                        .id(row_id)
                        .w_full()
                        .flex_shrink_0()
                        .gap(px(5.))
                        .p(px(8.))
                        .rounded(px(7.))
                        .when(active, |this| {
                            this.bg(theme::surface_hover())
                                .border_color(theme::accent().opacity(0.36))
                        })
                        .when(!active, |this| this.border_color(theme::transparent()))
                        .border_1()
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .font_family("monospace")
                                        .text_size(px(10.5))
                                        .text_color(theme::text_strong())
                                        .child(command_preview(&suggestion.command, 120)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.))
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .bg(theme::accent().opacity(0.12))
                                        .text_size(px(8.5))
                                        .text_color(theme::accent())
                                        .child(suggestion.match_kind.label()),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(5.))
                                .child(
                                    div()
                                        .px(px(5.))
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .bg(status_tone.opacity(0.12))
                                        .text_size(px(8.5))
                                        .text_color(status_tone)
                                        .child(status_label),
                                )
                                .child(
                                    div()
                                        .min_w(px(0.))
                                        .flex_1()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(9.))
                                        .text_color(theme::text_faint())
                                        .child(format!(
                                            "{} · {}",
                                            suggestion.cwd.as_deref().unwrap_or("cwd 未知"),
                                            format_command_time(suggestion.started_at_ms)
                                        )),
                                )
                                .child(
                                    div()
                                        .id(fill_id)
                                        .h(px(22.))
                                        .px(px(6.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(5.))
                                        .cursor_pointer()
                                        .hover(|style| style.bg(theme::surface_raised()))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.fill_terminal_command_suggestion(
                                                tab_id, fill_block, window, cx,
                                            );
                                        }))
                                        .child(
                                            div()
                                                .text_size(px(9.))
                                                .text_color(theme::text_muted())
                                                .child("填入"),
                                        )
                                        .test_support(),
                                )
                                .child(
                                    Button::new(run_id)
                                        .ghost()
                                        .h(px(22.))
                                        .px(px(6.))
                                        .rounded(px(5.))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.run_terminal_command_suggestion(
                                                tab_id, run_block, cx,
                                            );
                                        }))
                                        .label("重跑"),
                                ),
                        )
                        .test_support()
                        .into_any_element()
                })
                .collect::<Vec<_>>();
            v_flex()
                .w_full()
                .flex_shrink_0()
                .gap(px(7.))
                .px(px(10.))
                .pt(px(8.))
                .border_b_1()
                .border_color(theme::hairline_soft())
                .child(
                    h_flex()
                        .h(px(30.))
                        .px(px(8.))
                        .gap(px(6.))
                        .items_center()
                        .rounded(px(7.))
                        .border_1()
                        .border_color(theme::hairline())
                        .bg(theme::surface_inset())
                        .child(theme::icon(IconName::Search, 12., theme::text_faint()))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .capture_key_down(capture)
                                .child(
                                    Input::new(&input_entity)
                                        .id(input_id)
                                        .w_full(),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(9.))
                                .text_color(if query_too_long {
                                    theme::danger()
                                } else {
                                    theme::text_faint()
                                })
                                .child(format!(
                                    "{}/{}",
                                    suggestions.len(),
                                    blocks
                                        .iter()
                                        .filter(|block| {
                                            !block.command.trim().is_empty()
                                                && !block.command_truncated
                                        })
                                        .count()
                                )),
                        ),
                )
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(theme::text_faint())
                        .child("↑↓ 选择 · Ctrl/Cmd+Enter 填入搜索框 · Enter 重跑 · Esc 清除/关闭；不会修改远端 Shell 输入缓冲"),
                )
                .when(query_too_long, |this| {
                    this.child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::danger())
                            .child(format!(
                                "查询最多 {MAX_COMMAND_QUERY_CHARS} 个字符；过长时不会执行模糊匹配"
                            )),
                    )
                })
                .when(!query.is_empty() && !query_too_long, |this| {
                    this.child(
                        v_flex()
                            .id(suggestions_id)
                            .w_full()
                            .max_h(px(250.))
                            .overflow_y_scroll()
                            .gap(px(4.))
                            .when(suggestions.is_empty(), |this| {
                                this.child(
                                    div()
                                        .id(terminal_pane_element_id(
                                            "terminal-command-suggestions-empty",
                                            pane_tab_id,
                                        ))
                                        .w_full()
                                        .py(px(14.))
                                        .text_center()
                                        .text_size(px(10.))
                                        .text_color(theme::text_muted())
                                        .child("没有匹配的未截断历史命令"),
                                )
                            })
                            .children(rows)
                            .test_support(),
                    )
                })
                .when_some(suggestion_notice, |this, notice| {
                    this.child(
                        div()
                            .id(terminal_pane_element_id(
                                "terminal-command-suggestion-notice",
                                pane_tab_id,
                            ))
                            .w_full()
                            .px(px(7.))
                            .py(px(5.))
                            .rounded(px(6.))
                            .bg(theme::accent().opacity(0.08))
                            .text_size(px(9.5))
                            .text_color(theme::text_muted())
                            .child(notice)
                            .test_support(),
                    )
                })
                .pb(px(8.))
                .into_any_element()
        } else {
            div().into_any_element()
        };
        v_flex()
            .id(terminal_pane_element_id(
                "terminal-command-drawer",
                pane_tab_id,
            ))
            .w(px(336.))
            .h_full()
            .flex_shrink_0()
            .bg(theme::surface())
            .border_l_1()
            .border_color(theme::hairline_soft())
            .child(
                h_flex()
                    .h(px(38.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(6.))
                    .items_center()
                    .border_b_1()
                    .border_color(theme::hairline_soft())
                    .child(theme::icon(IconName::Clock, 14., theme::text_muted()))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child("命令历史"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child(format!("{} 块", blocks.len())),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id(terminal_pane_element_id(
                                "terminal-history-pause",
                                pane_tab_id,
                            ))
                            .h(px(24.))
                            .px(px(7.))
                            .flex()
                            .items_center()
                            .rounded(px(5.))
                            .cursor_pointer()
                            .bg(if paused {
                                theme::warning().opacity(0.15)
                            } else {
                                theme::transparent()
                            })
                            .hover(|style| style.bg(theme::surface_raised()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.toggle_terminal_history_pause(tab_id, window, cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(if paused {
                                        theme::warning()
                                    } else {
                                        theme::text_muted()
                                    })
                                    .child(if paused {
                                        "继续记录"
                                    } else {
                                        "暂停记录"
                                    }),
                            )
                            .test_support(),
                    )
                    .child(
                        div()
                            .id(terminal_pane_element_id(
                                "terminal-command-drawer-close",
                                pane_tab_id,
                            ))
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::surface_raised()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.toggle_terminal_command_drawer(tab_id, window, cx);
                            }))
                            .child(theme::icon(IconName::X, 12., theme::text_muted()))
                            .test_support(),
                    ),
            )
            .when(paused, |this| {
                this.child(
                    div()
                        .id(terminal_pane_element_id(
                            "terminal-history-paused-banner",
                            pane_tab_id,
                        ))
                        .mx(px(10.))
                        .mt(px(8.))
                        .px(px(9.))
                        .py(px(7.))
                        .rounded(px(7.))
                        .bg(theme::warning().opacity(0.12))
                        .border_1()
                        .border_color(theme::warning().opacity(0.22))
                        .text_size(px(10.5))
                        .text_color(theme::warning())
                        .child("历史已暂停 · 敏感提示期间不记录命令与输出")
                        .test_support(),
                )
            })
            .child(suggestion_panel)
            .child(list)
            .child(
                v_flex()
                    .flex_shrink_0()
                    .p(px(10.))
                    .gap(px(7.))
                    .border_t_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child(latest_summary),
                    )
                    .child(
                        Button::new(terminal_pane_element_id(
                            "terminal-command-rerun-latest",
                            pane_tab_id,
                        ))
                        .outline()
                        .h(px(28.))
                        .px(px(10.))
                        .rounded(px(7.))
                        .disabled(!can_rerun)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.rerun_latest_terminal_command(tab_id, cx);
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.))
                                .child(theme::icon(
                                    IconName::Play,
                                    11.,
                                    if can_rerun {
                                        theme::text_body()
                                    } else {
                                        theme::text_faint()
                                    },
                                ))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_medium()
                                        .text_color(if can_rerun {
                                            theme::text_body()
                                        } else {
                                            theme::text_faint()
                                        })
                                        .child(rerun_label),
                                ),
                        ),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn open_local_terminal_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let profile = self.local_terminal_profile.clone();
        let shell = cx.new(|cx| {
            InputState::new(window, cx).placeholder("留空自动探测，例如 /bin/zsh 或 pwsh.exe")
        });
        let cwd =
            cx.new(|cx| InputState::new(window, cx).placeholder("可选工作目录，如 ~/projects"));
        let args = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("每行一个参数，例如 --login")
                .rows(3)
        });
        let env = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("每行 KEY=value；值不会写入会话日志")
                .rows(4)
        });
        shell.update(cx, |state, cx| {
            state.set_value(profile.shell.clone(), window, cx);
            state.focus(window, cx);
        });
        cwd.update(cx, |state, cx| {
            state.set_value(profile.cwd.clone(), window, cx);
        });
        args.update(cx, |state, cx| {
            state.set_value(profile.args.join("\n"), window, cx);
        });
        let env_text = profile
            .env
            .iter()
            .map(|entry| format!("{}={}", entry.key, entry.value))
            .collect::<Vec<_>>()
            .join("\n");
        env.update(cx, |state, cx| {
            state.set_value(env_text, window, cx);
        });
        self.settings_open = false;
        self.local_terminal_dialog = Some(LocalTerminalSettingsDialog {
            shell,
            cwd,
            args,
            env,
            error: None,
        });
        cx.notify();
    }

    pub(super) fn close_local_terminal_settings(&mut self, cx: &mut Context<Self>) {
        self.local_terminal_dialog = None;
        cx.notify();
    }

    pub(super) fn save_local_terminal_settings(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.local_terminal_dialog.as_ref() else {
            return;
        };
        let shell = dialog.shell.read(cx).value().trim().to_owned();
        let cwd = dialog.cwd.read(cx).value().trim().to_owned();
        let args_text = dialog.args.read(cx).value().to_string();
        let env_text = dialog.env.read(cx).value().to_string();
        let args = parse_local_terminal_args(&args_text);
        let env = match parse_local_terminal_env(&env_text) {
            Ok(env) => env,
            Err(message) => {
                if let Some(dialog) = self.local_terminal_dialog.as_mut() {
                    dialog.error = Some(message);
                }
                cx.notify();
                return;
            }
        };
        let profile = LocalTerminalProfile {
            shell,
            cwd,
            args,
            env,
        };
        if let Err(message) = profile.to_local_shell_spec() {
            if let Some(dialog) = self.local_terminal_dialog.as_mut() {
                dialog.error = Some(message);
            }
            cx.notify();
            return;
        }
        self.local_terminal_profile = profile.clone();
        if let Some(runtime) = self.open_runtime() {
            let value = local_terminal_profile_json(&profile);
            let result = runtime.update_settings_blocking(move |settings| {
                settings
                    .extra
                    .insert(LOCAL_TERMINAL_SETTINGS_KEY.to_owned(), value);
            });
            if let Err(error) = result {
                if let Some(dialog) = self.local_terminal_dialog.as_mut() {
                    dialog.error = Some(format!("保存失败 ({}): {error}", error.code()));
                }
                cx.notify();
                return;
            }
        }
        self.local_terminal_dialog = None;
        self.model.activity = "本地终端配置已保存（环境变量值不写入日志）".to_owned();
        cx.notify();
    }

    pub(super) fn local_terminal_settings_overlay(
        &self,
        dialog: &LocalTerminalSettingsDialog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let error_block = dialog.error.as_ref().map(|message| {
            div()
                .id("local-shell-settings-error")
                .w_full()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(7.))
                .bg(theme::danger().opacity(0.10))
                .text_size(px(11.))
                .text_color(theme::danger())
                .child(message.clone())
                .test_support()
        });
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .id("local-shell-settings-dialog")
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
                                        IconName::SquareTerminal,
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
                                            .child("本地终端配置"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(theme::text_muted())
                                            .child("自定义 Shell、工作目录、参数与环境变量；配置保存到本地工作区"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("local-shell-settings-close")
                                    .size(px(28.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(8.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_local_terminal_settings(cx);
                                    }))
                                    .child(theme::icon(IconName::X, 15., theme::text_muted()))
                                    .test_support(),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("local-shell-settings-body")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .px(px(18.))
                            .py(px(14.))
                            .gap(px(10.))
                            .child(terminal_form_field(
                                "Shell 程序",
                                Input::new(&dialog.shell)
                                    .id("local-shell-program")
                                    .w_full(),
                            ))
                            .child(terminal_form_field(
                                "工作目录",
                                Input::new(&dialog.cwd)
                                    .id("local-shell-cwd")
                                    .w_full(),
                            ))
                            .child(terminal_form_field(
                                "启动参数（每行一个）",
                                div()
                                    .id("local-shell-args")
                                    .w_full()
                                    .child(Textarea::new(&dialog.args).w_full()),
                            ))
                            .child(terminal_form_field(
                                "环境变量（每行 KEY=value）",
                                div()
                                    .id("local-shell-env")
                                    .w_full()
                                    .child(Textarea::new(&dialog.env).w_full()),
                            ))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child("环境变量值只保存在本地工作区设置中，不会写入会话日志、命令历史或状态提示。"),
                            )
                            .when_some(error_block, |this, error| this.child(error)),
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
                                    .child("保存后新开的本地标签生效"),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        Button::new("local-shell-settings-cancel")
                                            .ghost()
                                            .h(px(32.))
                                            .px(px(12.))
                                            .rounded(px(8.))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.close_local_terminal_settings(cx);
                                            }))
                                            .label("取消"),
                                    )
                                    .child(
                                        Button::new("local-shell-settings-save")
                                            .primary()
                                            .h(px(32.))
                                            .px(px(14.))
                                            .rounded(px(8.))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.save_local_terminal_settings(cx);
                                            }))
                                            .label("保存"),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn terminal_search_bar(
        &self,
        tab_id: u64,
        search: &TerminalSearch,
        pane_tab_id: Option<u64>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let match_label = if search.query.is_empty() {
            "输入关键词".to_owned()
        } else if search.matches.is_empty() {
            "无匹配".to_owned()
        } else {
            format!(
                "{}/{}",
                search.active.unwrap_or(0).min(search.matches.len() - 1) + 1,
                search.matches.len()
            )
        };
        h_flex()
            .h(px(36.))
            .flex_shrink_0()
            .px(px(12.))
            .gap(px(6.))
            .items_center()
            .bg(theme::surface_raised())
            .border_b_1()
            .border_color(theme::hairline())
            .child(
                Input::new(&search.input)
                    .id(terminal_pane_element_id(
                        "terminal-search-input",
                        pane_tab_id,
                    ))
                    .w(px(250.)),
            )
            .child(
                div()
                    .w(px(64.))
                    .text_size(px(10.))
                    .text_color(if search.query.is_empty() || !search.matches.is_empty() {
                        theme::text_faint()
                    } else {
                        theme::warning()
                    })
                    .child(match_label),
            )
            .child(
                Button::new(terminal_pane_element_id(
                    "terminal-search-prev",
                    pane_tab_id,
                ))
                .ghost()
                .h(px(24.))
                .px(px(6.))
                .rounded(px(5.))
                .disabled(search.matches.is_empty())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.jump_terminal_search(tab_id, false, cx);
                }))
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme::text_body())
                        .child("上一个"),
                ),
            )
            .child(
                Button::new(terminal_pane_element_id(
                    "terminal-search-next",
                    pane_tab_id,
                ))
                .ghost()
                .h(px(24.))
                .px(px(6.))
                .rounded(px(5.))
                .disabled(search.matches.is_empty())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.jump_terminal_search(tab_id, true, cx);
                }))
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme::text_body())
                        .child("下一个"),
                ),
            )
            .child(div().flex_1())
            .child(
                Button::new(terminal_pane_element_id(
                    "terminal-search-close",
                    pane_tab_id,
                ))
                .ghost()
                .h(px(24.))
                .px(px(6.))
                .rounded(px(5.))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close_terminal_search(tab_id, window, cx);
                }))
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme::text_faint())
                        .child("关闭"),
                ),
            )
            .into_any_element()
    }

    pub(super) fn terminal_auth_prompt_overlay(
        &self,
        tab_id: u64,
        prompt: &TerminalAuthPromptUi,
        pane_tab_id: Option<u64>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut fields = v_flex()
            .id(terminal_pane_element_id(
                "terminal-auth-prompt-fields",
                pane_tab_id,
            ))
            .gap(px(8.));
        for (index, field) in prompt.prompt.prompts.iter().enumerate() {
            let active = prompt.active == index;
            let answer = prompt
                .answers
                .get(index)
                .map(SecretString::expose)
                .unwrap_or_default();
            let cursor = prompt.cursors.get(index).copied().unwrap_or(0);
            let rendered = if answer.is_empty() {
                if field.echo {
                    "输入响应…".to_owned()
                } else {
                    "输入隐藏响应…".to_owned()
                }
            } else {
                let mut value = if field.echo {
                    answer.to_owned()
                } else {
                    "•".repeat(answer.chars().count())
                };
                if active {
                    let byte_index =
                        terminal_auth_char_index(&value, cursor.min(value.chars().count()));
                    value.insert(byte_index, '▌');
                }
                value
            };
            fields = fields.child(
                div()
                    .id(terminal_pane_element_id(
                        &format!("terminal-auth-prompt-field-{index}"),
                        pane_tab_id,
                    ))
                    .w_full()
                    .p(px(9.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if active {
                        theme::accent().opacity(0.65)
                    } else {
                        theme::hairline()
                    })
                    .bg(if active {
                        theme::accent().opacity(0.08)
                    } else {
                        theme::terminal_bg().opacity(0.65)
                    })
                    .cursor_text()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(tab) =
                            this.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id)
                            && let Some(prompt) = tab.auth_prompt.as_mut()
                        {
                            prompt.active = index;
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(theme::text_muted())
                            .child(if field.prompt.trim().is_empty() {
                                format!("响应 {}", index + 1)
                            } else {
                                field.prompt.clone()
                            }),
                    )
                    .child(
                        div()
                            .mt(px(5.))
                            .min_h(px(22.))
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(12.5))
                            .text_color(if answer.is_empty() {
                                theme::text_faint()
                            } else if active {
                                theme::text_strong()
                            } else {
                                theme::text_body()
                            })
                            .child(rendered),
                    )
                    .test_support(),
            );
        }

        div()
            .id(terminal_pane_element_id(
                "terminal-auth-prompt",
                pane_tab_id,
            ))
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CDC))
            .child(
                v_flex()
                    .w(px(520.))
                    .max_h(px(440.))
                    .gap(px(12.))
                    .p(px(16.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(10.))
                            .child(icon_tile(IconName::Lock, theme::accent(), 34.))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child("SSH 认证"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child("服务器请求额外验证；响应仅发送到当前会话，不写入日志、凭据或会话历史。"),
                                    ),
                            ),
                    )
                    .when(prompt.prompt.prompts.is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme::text_muted())
                                .child("服务器请求继续认证，无需填写响应。"),
                        )
                    })
                    .child(fields.flex_1().min_h(px(0.)).overflow_y_scroll())
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(10.))
                                    .text_color(theme::text_faint())
                                    .child("Enter 提交 · Tab 切换字段 · Esc 取消"),
                            )
                            .child(
                                Button::new(terminal_pane_element_id(
                                    "terminal-auth-prompt-cancel",
                                    pane_tab_id,
                                ))
                                    .ghost()
                                    .h(px(30.))
                                    .px(px(10.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.cancel_terminal_auth_prompt(tab_id, cx);
                                    }))
                                    .label("取消"),
                            )
                            .child(
                                Button::new(terminal_pane_element_id(
                                    "terminal-auth-prompt-submit",
                                    pane_tab_id,
                                ))
                                    .primary()
                                    .h(px(30.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.submit_terminal_auth_prompt(tab_id, cx);
                                    }))
                                    .label("提交响应"),
                            ),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn terminal_window(
        &self,
        node_name: &str,
        endpoint: &str,
        snapshot: &TerminalSnapshot,
        live: Option<&LiveTerminal>,
        pane_tab_id: Option<u64>,
        preview_protocol: Option<MachineProtocol>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono = cx.theme().mono_font_family.clone();
        let reconnect_tab = live.map(|tab| tab.id);
        let session_id = live.map(LiveTerminal::dom_key);
        let has_transient_title = session_id
            .as_deref()
            .is_some_and(|session_id| self.terminal_triggers.transient_title(session_id).is_some());
        let trigger_notice = self
            .terminal_triggers
            .latest_notification
            .clone()
            .filter(|_| pane_tab_id.is_none_or(|tab_id| self.active_terminal == Some(tab_id)));
        let trigger_highlight =
            self.terminal_triggers
                .latest_highlight
                .clone()
                .filter(|highlight| {
                    session_id
                        .as_deref()
                        .is_some_and(|session_id| session_id == highlight.session_id)
                });
        let grid_bounds = live.map(|tab| tab.grid_bounds.clone());
        let input_target = live.map(|tab| (tab.focus.clone(), cx.entity()));
        let selection = live.and_then(|tab| tab.selection);
        let search_state = live.and_then(|tab| tab.search.as_ref());
        let auth_prompt_state = live.and_then(|tab| tab.auth_prompt.as_ref());
        let is_local = live.is_some_and(|tab| tab.kind == TerminalKind::Local);
        let protocol = live
            .map(LiveTerminal::protocol)
            .or(preview_protocol)
            .unwrap_or(MachineProtocol::Ssh);
        let is_telnet = protocol == MachineProtocol::Telnet;
        let telnet_demo = live.is_some_and(|tab| {
            tab.kind == TerminalKind::Telnet
                && tab.telnet_session.is_none()
                && matches!(tab.status, TerminalStatus::Connected)
        });
        let telnet_preview = is_telnet && (live.is_none() || telnet_demo);
        let transport_label = if is_local {
            "本地"
        } else if telnet_preview {
            "Telnet 演示"
        } else {
            protocol.label()
        };
        let cwd = snapshot.cwd.clone();
        let history_paused = live.is_some_and(LiveTerminal::history_paused);
        let font_size = self.terminal_font_size;
        let row_height = terminal_row_height_for_font(font_size);
        let palette = self.terminal_layout.active_palette();
        let background = theme::hex(palette.background);
        let cursor_color = theme::hex(palette.cursor);
        let is_split_pane = pane_tab_id.is_some() && self.terminal_valid_pane_ids().len() > 1;
        let lines = terminal_lines(snapshot, &mono, font_size, row_height, palette);
        let screen_text = snapshot_plain_text(snapshot);
        let context_screen_text = screen_text.clone();
        let cols = usize::from(snapshot.size.cols);
        let rows = usize::from(snapshot.size.rows);
        let cell_width = mono_cell_width(mono.as_ref(), font_size);
        let keyword_overlays = terminal_keyword_overlays(
            snapshot,
            &self.terminal_layout.keyword_highlights,
            cell_width,
            row_height,
            &terminal_pane_element_id("terminal-keyword-highlight", pane_tab_id),
        );
        let cursor_row = snapshot.cursor.line + i32::try_from(snapshot.display_offset).unwrap_or(0);
        let ime_preedit = reconnect_tab.and_then(|tab_id| {
            let ime = &self.terminal_layout.ime;
            if ime.tab_id != Some(tab_id) || ime.text.is_empty() || cols == 0 || rows == 0 {
                return None;
            }
            let row = usize::try_from(cursor_row.max(0))
                .unwrap_or(0)
                .min(rows.saturating_sub(1));
            let column = snapshot.cursor.column.min(cols.saturating_sub(1));
            Some((
                ime.text.clone(),
                column as f32 * cell_width,
                row as f32 * row_height,
            ))
        });
        let mut terminal_image_layers = Vec::new();
        if let Some(tab_id) = reconnect_tab {
            let display_offset = i64::try_from(snapshot.display_offset).unwrap_or(i64::MAX);
            for image in &snapshot.images {
                let Some(anchor_row) = image.anchor.line.checked_add(display_offset) else {
                    continue;
                };
                let Ok(row) = usize::try_from(anchor_row) else {
                    continue;
                };
                if row >= rows || image.anchor.column >= cols {
                    continue;
                }
                let left = image.anchor.column as f32 * cell_width;
                let top = row as f32 * row_height;
                let available_width = (cols - image.anchor.column) as f32 * cell_width;
                let available_height = (rows - row) as f32 * row_height;
                let Some((width, height)) = terminal_image_display_size(
                    image,
                    cell_width,
                    row_height,
                    available_width,
                    available_height,
                ) else {
                    continue;
                };
                let source = self.terminal_image_source(tab_id, image);
                terminal_image_layers.push(
                    div()
                        .id(terminal_pane_element_id(
                            &format!("terminal-image-{}", image.id),
                            pane_tab_id,
                        ))
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(width))
                        .h(px(height))
                        .overflow_hidden()
                        .rounded(px(2.))
                        .child(
                            gpui::img(source)
                                .size_full()
                                .object_fit(gpui::ObjectFit::Contain),
                        )
                        .test_support()
                        .into_any_element(),
                );
            }
        }
        let show_cursor = snapshot.cursor.visible
            && cursor_row >= 0
            && (cursor_row as usize) < rows
            && snapshot.cursor.column < cols
            && auth_prompt_state.is_none()
            && live.is_none_or(|live| {
                matches!(
                    live.status,
                    TerminalStatus::Connecting | TerminalStatus::Connected
                )
            });
        let (tab_dot, footer_dot, footer_text, footer_failed) = match live {
            None => (
                theme::success(),
                theme::success(),
                if telnet_preview {
                    "UTF-8 · xterm-256color · Telnet 演示会话（预览模式）".to_owned()
                } else {
                    "UTF-8 · xterm-256color · 演示会话".to_owned()
                },
                false,
            ),
            Some(live) => match &live.status {
                TerminalStatus::Connecting => (
                    theme::warning(),
                    theme::warning(),
                    if auth_prompt_state.is_some() {
                        "等待 SSH 认证输入".to_owned()
                    } else if is_local {
                        "正在启动本地终端…".to_owned()
                    } else if is_telnet {
                        "正在连接 Telnet 服务…".to_owned()
                    } else {
                        "正在建立 SSH 会话…".to_owned()
                    },
                    false,
                ),
                TerminalStatus::Connected => (
                    theme::success(),
                    theme::success(),
                    if is_local {
                        "本地终端已连接 · UTF-8 · xterm-256color".to_owned()
                    } else if telnet_preview {
                        "Telnet 演示会话 · 未连接真实主机".to_owned()
                    } else if is_telnet {
                        "Telnet 已连接 · 明文传输 · 无 OSC 集成".to_owned()
                    } else {
                        "SSH 已连接 · UTF-8 · xterm-256color".to_owned()
                    },
                    false,
                ),
                TerminalStatus::Closed => (
                    theme::text_faint(),
                    theme::text_faint(),
                    "会话已结束".to_owned(),
                    false,
                ),
                TerminalStatus::Failed(message) => {
                    (theme::danger(), theme::danger(), message.clone(), true)
                }
            },
        };
        let status_overlay = if auth_prompt_state.is_some() {
            None
        } else {
            match live.map(|live| &live.status) {
                Some(TerminalStatus::Connecting) => Some((
                    IconName::SquareTerminal,
                    theme::warning(),
                    if is_local {
                        "正在启动本地终端…".to_owned()
                    } else if is_telnet {
                        "正在连接 Telnet 会话…".to_owned()
                    } else {
                        "正在建立 SSH 会话…".to_owned()
                    },
                    if is_local {
                        "正在打开本机 PTY 并加载 Shell。".to_owned()
                    } else if is_telnet {
                        "正在建立 Telnet 连接并协商终端选项。".to_owned()
                    } else {
                        "正在通过已固定的主机指纹连接节点。".to_owned()
                    },
                    false,
                )),
                Some(TerminalStatus::Closed) => Some((
                    IconName::SquareTerminal,
                    theme::text_muted(),
                    "会话已结束".to_owned(),
                    "终端输出保持不变，可重新连接后继续操作。".to_owned(),
                    true,
                )),
                Some(TerminalStatus::Failed(message)) => Some((
                    IconName::CircleAlert,
                    theme::danger(),
                    if is_local {
                        "无法启动本地终端".to_owned()
                    } else if is_telnet {
                        "无法建立 Telnet 会话".to_owned()
                    } else {
                        "无法建立 SSH 会话".to_owned()
                    },
                    message
                        .strip_prefix("无法建立 SSH 会话 ")
                        .or_else(|| message.strip_prefix("无法建立 Telnet 会话 "))
                        .or_else(|| message.strip_prefix("无法启动本地终端 "))
                        .unwrap_or(message)
                        .to_owned(),
                    true,
                )),
                _ => None,
            }
        };

        let preview_id = pane_tab_id
            .map(|tab_id| format!("terminal-preview-{tab_id}"))
            .unwrap_or_else(|| "terminal-preview".to_owned());
        let surface_id = pane_tab_id
            .map(|tab_id| format!("terminal-surface-{tab_id}"))
            .unwrap_or_else(|| "terminal-surface".to_owned());
        let context_menu = self
            .terminal_layout
            .context_menu
            .filter(|menu| reconnect_tab == Some(menu.tab_id));
        let surface = div()
            .id(surface_id)
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .p(px(16.));
        let surface = if let Some(live) = live {
            let focus = live.focus.clone();
            let context_menu_focus = focus.clone();
            surface
                .track_focus(&focus)
                .key_context("Terminal")
                .cursor_text()
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                    this.handle_terminal_key(event, cx);
                }))
                .on_scroll(cx.listener(|this, event: &ScrollEvent, _window, cx| {
                    this.handle_terminal_scroll(event, cx);
                    cx.stop_propagation();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        if this.terminal_context_menu_contains(event.position) {
                            cx.stop_propagation();
                            return;
                        }
                        this.terminal_layout.context_menu = None;
                        if let Some(tab_id) = pane_tab_id {
                            this.active_terminal = Some(tab_id);
                        }
                        window.focus(&focus, cx);
                        if (event.modifiers.platform || event.modifiers.control)
                            && this.open_terminal_hyperlink_at(event.position, cx)
                        {
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        this.begin_terminal_selection(event.position, cx);
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        if let Some(tab_id) = reconnect_tab {
                            this.active_terminal = Some(tab_id);
                        }
                        window.focus(&context_menu_focus, cx);
                        this.open_terminal_context_menu(event.position, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                    if event.dragging() {
                        this.update_terminal_selection(event.position, cx);
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseUpEvent, _, cx| {
                        this.update_terminal_selection(event.position, cx);
                    }),
                )
        } else {
            surface
        };

        v_flex()
            .id(preview_id)
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(background)
            .child(
                h_flex()
                    .h(px(34.))
                    .flex_shrink_0()
                    .px(px(14.))
                    .gap(px(10.))
                    .items_center()
                    .bg(background)
                    .border_b_1()
                    .border_color(theme::hairline_soft())
                    .child(div().size(px(6.)).rounded(px(999.)).bg(tab_dot))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_medium()
                            .text_color(theme::text_body())
                            .child(node_name.to_owned()),
                    )
                    .when(has_transient_title, |this| {
                        let tab_id = reconnect_tab;
                        this.child(
                            h_flex()
                                .items_center()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .px(px(5.))
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .bg(theme::accent().opacity(0.12))
                                        .text_size(px(9.))
                                        .text_color(theme::accent())
                                        .child("临时标题"),
                                )
                                .child(
                                    div()
                                        .id(terminal_pane_element_id(
                                            "terminal-trigger-title-reset",
                                            pane_tab_id,
                                        ))
                                        .size(px(20.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(5.))
                                        .cursor_pointer()
                                        .hover(|style| style.bg(theme::surface_raised()))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(tab_id) = tab_id {
                                                this.reset_terminal_trigger_title(tab_id, cx);
                                            }
                                        }))
                                        .child(theme::icon(
                                            IconName::RefreshCw,
                                            11.,
                                            theme::text_muted(),
                                        ))
                                        .test_support(),
                                ),
                        )
                    })
                    .when(!is_split_pane, |this| {
                        this.child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(11.))
                                .text_color(theme::text_faint())
                                .child(endpoint.to_owned()),
                        )
                    })
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(theme::surface())
                            .text_size(px(9.5))
                            .font_medium()
                            .text_color(theme::text_muted())
                            .child(transport_label),
                    )
                    .when_some(cwd.clone(), |this, cwd| {
                        if is_split_pane {
                            return this;
                        }
                        let chip_cwd = cwd.clone();
                        let open_cwd = cwd.clone();
                        let tab_id = reconnect_tab;
                        this.child(
                            h_flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .id(terminal_pane_element_id(
                                            "terminal-cwd-chip",
                                            pane_tab_id,
                                        ))
                                        .h(px(22.))
                                        .max_w(px(220.))
                                        .px(px(7.))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .rounded(px(5.))
                                        .cursor_pointer()
                                        .hover(|style| style.bg(theme::surface_raised()))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(tab_id) = tab_id {
                                                this.activate_terminal_cwd(
                                                    tab_id,
                                                    chip_cwd.clone(),
                                                    cx,
                                                );
                                            }
                                        }))
                                        .child(theme::icon(
                                            IconName::Folder,
                                            11.,
                                            theme::text_faint(),
                                        ))
                                        .child(
                                            div()
                                                .min_w(px(0.))
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .font_family(mono.clone())
                                                .text_size(px(10.))
                                                .text_color(theme::text_muted())
                                                .child(cwd),
                                        )
                                        .test_support(),
                                )
                                .when(is_local, |this| {
                                    this.child(
                                        div()
                                            .id(terminal_pane_element_id(
                                                "terminal-cwd-open",
                                                pane_tab_id,
                                            ))
                                            .size(px(22.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(5.))
                                            .cursor_pointer()
                                            .hover(|style| style.bg(theme::surface_raised()))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_local_terminal_cwd(&open_cwd, cx);
                                            }))
                                            .child(theme::icon(
                                                IconName::FolderOpen,
                                                11.,
                                                theme::text_muted(),
                                            ))
                                            .test_support(),
                                    )
                                }),
                        )
                    })
                    .child(div().flex_1())
                    .when(
                        reconnect_tab.is_some() && !is_telnet,
                        |this| {
                            let Some(tab_id) = reconnect_tab else {
                                return this;
                            };
                        this.child(
                            div()
                                .id(terminal_pane_element_id(
                                    "terminal-command-drawer-toggle",
                                    pane_tab_id,
                                ))
                                .h(px(24.))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .rounded(px(6.))
                                .when(
                                    live.is_some_and(|tab| tab.command_drawer_open),
                                    |style| style.bg(theme::surface_raised()),
                                )
                                .cursor_pointer()
                                .hover(|style| style.bg(theme::surface_raised()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.toggle_terminal_command_drawer(tab_id, window, cx);
                                }))
                                .child(theme::icon(IconName::Clock, 13., theme::text_muted()))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme::text_muted())
                                        .child("历史"),
                                )
                                .test_support(),
                        )
                        },
                    )
                    .when_some(reconnect_tab, |this, tab_id| {
                        this.child(
                            div()
                                .id(terminal_pane_element_id(
                                    "terminal-search-open",
                                    pane_tab_id,
                                ))
                                .h(px(24.))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(|style| style.bg(theme::surface_raised()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.toggle_terminal_search(tab_id, window, cx);
                                }))
                                .child(theme::icon(IconName::Search, 13., theme::text_muted()))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme::text_muted())
                                        .child("查找"),
                                )
                                .test_support(),
                        )
                    })
                    .when(is_split_pane, |this| {
                        let tab_id = reconnect_tab.expect("split pane belongs to a live tab");
                        this.child(
                            div()
                                .id(terminal_pane_element_id(
                                    "terminal-detach-pane",
                                    pane_tab_id,
                                ))
                                .size(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(|style| style.bg(theme::surface_raised()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.detach_terminal_pane(tab_id, cx);
                                }))
                                .child(theme::icon(
                                    IconName::Minimize2,
                                    12.,
                                    theme::text_muted(),
                                ))
                                .test_support(),
                        )
                    })
                    .when(self.active_terminal.is_some(), |this| {
                        this.child(
                            div()
                                .id(terminal_pane_element_id(
                                    "close-terminal-session",
                                    pane_tab_id,
                                ))
                                .size(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(|style| style.bg(theme::surface_raised()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_terminal_session(cx);
                                }))
                                .child(theme::icon(IconName::X, 13., theme::text_muted()))
                                .test_support(),
                        )
                    })
                    .when(!is_split_pane, |this| {
                        this.child(
                            div()
                                .id(terminal_pane_element_id(
                                    "terminal-copy-screen",
                                    pane_tab_id,
                                ))
                                .size(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(|style| style.bg(theme::surface_raised()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        screen_text.clone(),
                                    ));
                                    this.model.activity = format!(
                                        "已复制终端屏幕（{} 字符）",
                                        screen_text.chars().count()
                                    );
                                    cx.notify();
                                }))
                                .child(theme::icon(IconName::Copy, 13., theme::text_muted()))
                                .test_support(),
                        )
                        .child(
                            h_flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .id(terminal_pane_element_id(
                                            "terminal-font-dec",
                                            pane_tab_id,
                                        ))
                                        .size(px(22.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(5.))
                                        .cursor_pointer()
                                        .hover(|style| style.bg(theme::surface_raised()))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.zoom_terminal_font(-1.0, window, cx);
                                        }))
                                        .child(theme::icon(
                                            IconName::Minus,
                                            12.,
                                            theme::text_muted(),
                                        ))
                                        .test_support(),
                                )
                                .child(
                                    div()
                                        .w(px(38.))
                                        .text_center()
                                        .text_size(px(10.5))
                                        .text_color(theme::text_faint())
                                        .child(format!("{font_size:.0}px")),
                                )
                                .child(
                                    div()
                                        .id(terminal_pane_element_id(
                                            "terminal-font-inc",
                                            pane_tab_id,
                                        ))
                                        .size(px(22.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(5.))
                                        .cursor_pointer()
                                        .hover(|style| style.bg(theme::surface_raised()))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.zoom_terminal_font(1.0, window, cx);
                                        }))
                                        .child(theme::icon(
                                            IconName::Plus,
                                            12.,
                                            theme::text_muted(),
                                        ))
                                        .test_support(),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme::text_faint())
                                .child(format!(
                                    "{}×{}",
                                    snapshot.size.cols, snapshot.size.rows
                                )),
                        )
                    }),
            )
            .when(telnet_preview, |this| {
                this.child(
                    div()
                        .id(terminal_pane_element_id(
                            "telnet-preview-notice",
                            pane_tab_id,
                        ))
                        .flex_shrink_0()
                        .px(px(12.))
                        .py(px(7.))
                        .bg(theme::warning().opacity(0.10))
                        .border_b_1()
                        .border_color(theme::warning().opacity(0.22))
                        .text_size(px(10.5))
                        .text_color(theme::warning())
                        .child("预览模式 · 上方为 Telnet 演示输出，未连接真实主机；真实会话为明文协议，且不启用命令块/输出触发器。")
                        .test_support(),
                )
            })
            .when(is_telnet && !telnet_preview, |this| {
                this.child(
                    div()
                        .id(terminal_pane_element_id(
                            "telnet-security-notice",
                            pane_tab_id,
                        ))
                        .flex_shrink_0()
                        .px(px(12.))
                        .py(px(5.))
                        .gap(px(7.))
                        .flex()
                        .items_center()
                        .bg(theme::warning().opacity(0.08))
                        .border_b_1()
                        .border_color(theme::warning().opacity(0.2))
                        .text_size(px(10.))
                        .text_color(theme::warning())
                        .child(theme::icon(IconName::CircleAlert, 11., theme::warning()))
                        .child("Telnet 明文会话 · 输入不写入应用日志 · 无 OSC 命令块/输出触发器集成")
                        .test_support(),
                )
            })
            .when_some(trigger_notice, |this, notice| {
                this.child(
                    h_flex()
                        .id(terminal_pane_element_id(
                            "terminal-trigger-notice",
                            pane_tab_id,
                        ))
                        .flex_shrink_0()
                        .min_h(px(30.))
                        .px(px(12.))
                        .py(px(5.))
                        .gap(px(8.))
                        .items_center()
                        .bg(theme::accent().opacity(0.08))
                        .border_b_1()
                        .border_color(theme::hairline_soft())
                        .child(theme::icon(IconName::Zap, 12., theme::accent()))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.5))
                                .font_medium()
                                .text_color(theme::accent())
                                .child("触发器通知"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(11.))
                                .text_color(theme::text_body())
                                .child(format!(
                                    "{} · {} · {} · {}",
                                    notice.session_label,
                                    notice.rule_name,
                                    notice.title,
                                    notice.body
                                )),
                        )
                        .child(
                            div()
                                .id(terminal_pane_element_id(
                                    "terminal-trigger-notice-dismiss",
                                    pane_tab_id,
                                ))
                                .size(px(20.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .cursor_pointer()
                                .hover(|style| style.bg(theme::surface_raised()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.terminal_triggers.latest_notification = None;
                                    cx.notify();
                                }))
                                .child(theme::icon(IconName::X, 11., theme::text_faint()))
                                .test_support(),
                        )
                        .test_support(),
                )
            })
            .when_some(trigger_highlight, |this, highlight| {
                let color = trigger_highlight_color(&highlight.color);
                let label = highlight
                    .label
                    .clone()
                    .filter(|label| !label.trim().is_empty())
                    .unwrap_or_else(|| "匹配高亮".to_owned());
                this.child(
                    h_flex()
                        .id(terminal_pane_element_id(
                            "terminal-trigger-highlight-banner",
                            pane_tab_id,
                        ))
                        .flex_shrink_0()
                        .min_h(px(30.))
                        .px(px(12.))
                        .py(px(5.))
                        .gap(px(8.))
                        .items_center()
                        .bg(color.opacity(0.10))
                        .border_b_1()
                        .border_color(theme::hairline_soft())
                        .child(div().size(px(7.)).rounded(px(999.)).bg(color))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.5))
                                .font_medium()
                                .text_color(color)
                                .child(label),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_family(mono.clone())
                                .text_size(px(10.5))
                                .text_color(theme::text_muted())
                                .child(trigger_line_excerpt(&highlight.line, 280)),
                        )
                        .child(
                            div()
                                .id(terminal_pane_element_id(
                                    "terminal-trigger-highlight-dismiss",
                                    pane_tab_id,
                                ))
                                .size(px(20.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .cursor_pointer()
                                .hover(|style| style.bg(theme::surface_raised()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.terminal_triggers.latest_highlight = None;
                                    cx.notify();
                                }))
                                .child(theme::icon(IconName::X, 11., theme::text_faint()))
                                .test_support(),
                        )
                        .test_support(),
                )
            })
            .when_some(search_state, |this, search| {
                let tab_id = reconnect_tab.expect("search belongs to a live terminal");
                this.child(self.terminal_search_bar(tab_id, search, pane_tab_id, cx))
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        surface
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.))
                                    .when_some(grid_bounds, move |this, slot| {
                                        this.child(
                                            gpui::canvas(
                                                move |bounds, _, _| slot.set(Some(bounds)),
                                                move |bounds, _, window, cx| {
                                                    if let Some((focus, entity)) =
                                                        input_target.as_ref()
                                                    {
                                                        window.handle_input(
                                                            focus,
                                                            gpui::ElementInputHandler::new(
                                                                bounds,
                                                                entity.clone(),
                                                            ),
                                                            cx,
                                                        );
                                                    }
                                                },
                                            )
                                            .absolute()
                                            .inset_0(),
                                        )
                                    })
                                    .children(keyword_overlays)
                                    .children(lines)
                                    .children(terminal_image_layers)
                                    .when_some(selection, |this, selection| {
                                        this.children(terminal_selection_overlays(
                                            selection,
                                            snapshot,
                                            cell_width,
                                            row_height,
                                        ))
                                    })
                                    .when_some(search_state, |this, search| {
                                        this.children(terminal_search_overlays(
                                            &search.matches,
                                            search.active,
                                            snapshot,
                                            cell_width,
                                            row_height,
                                        ))
                                    })
                                    .when_some(context_menu, |this, menu| {
                                        this.child(
                                            div()
                                                .id(terminal_pane_element_id(
                                                    "terminal-context-backdrop",
                                                    pane_tab_id,
                                                ))
                                                .absolute()
                                                .inset_0()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.terminal_layout.context_menu = None;
                                                        cx.stop_propagation();
                                                        cx.notify();
                                                    }),
                                                )
                                                .on_mouse_up(
                                                    MouseButton::Left,
                                                    cx.listener(|_, _, _, cx| {
                                                        cx.stop_propagation()
                                                    }),
                                                )
                                                .test_support(),
                                        )
                                        .child(self.terminal_context_menu(
                                            menu,
                                            pane_tab_id,
                                            &context_screen_text,
                                            live,
                                            cx,
                                        ))
                                    })
                                    .when_some(ime_preedit, |this, (text, left, top)| {
                                        this.child(
                                            div()
                                                .id(terminal_pane_element_id(
                                                    "terminal-ime-preedit",
                                                    pane_tab_id,
                                                ))
                                                .absolute()
                                                .left(px(left))
                                                .top(px(top))
                                                .min_w(px(cell_width))
                                                .h(px(row_height))
                                                .px(px(4.))
                                                .flex()
                                                .items_center()
                                                .rounded(px(4.))
                                                .bg(theme::accent().opacity(0.92))
                                                .border_1()
                                                .border_color(theme::accent_bright())
                                                .text_size(px(font_size - 1.))
                                                .text_color(theme::accent_ink())
                                                .child(text)
                                                .test_support(),
                                        )
                                    })
                                    .when(show_cursor, |this| {
                                        this.child(
                                            div()
                                                .absolute()
                                                .left(px(
                                                    snapshot.cursor.column as f32 * cell_width
                                                ))
                                                .top(px(cursor_row as f32 * row_height))
                                                .w(px(cell_width))
                                                .h(px(row_height - 1.))
                                                .rounded(px(2.))
                                                .bg(cursor_color.opacity(0.22))
                                                .border_1()
                                                .border_color(cursor_color),
                                        )
                                    })
                                    .when_some(auth_prompt_state, |this, prompt| {
                                        let tab_id =
                                            reconnect_tab.expect("auth prompt belongs to a live tab");
                                        this.child(self.terminal_auth_prompt_overlay(
                                            tab_id,
                                            prompt,
                                            pane_tab_id,
                                            cx,
                                        ))
                                    })
                                    .when_some(
                                        status_overlay,
                                        |this, (icon, tone, title, detail, retry)| {
                                            this.child(
                                                div()
                                                    .absolute()
                                                    .inset_0()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(
                                                        v_flex()
                                                            .items_center()
                                                            .gap(px(8.))
                                                            .max_w(px(480.))
                                                            .child(icon_tile(icon, tone, 40.))
                                                            .child(
                                                                div()
                                                                    .text_size(px(14.))
                                                                    .font_semibold()
                                                                    .text_color(theme::text_strong())
                                                                    .child(title),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_center()
                                                                    .text_size(px(10.5))
                                                                    .text_color(theme::text_muted())
                                                                    .child(detail),
                                                            )
                                                            .when(retry, |this| {
                                                                this.child(
                                                                    Button::new(
                                                                        terminal_pane_element_id(
                                                                            "reconnect-terminal",
                                                                            pane_tab_id,
                                                                        ),
                                                                    )
                                                                    .outline()
                                                                    .h(px(30.))
                                                                    .px(px(12.))
                                                                    .rounded(px(8.))
                                                                    .on_click(cx.listener(
                                                                        move |this,
                                                                              _,
                                                                              window,
                                                                              cx| {
                                                                            if let Some(tab_id) =
                                                                                reconnect_tab
                                                                            {
                                                                                this.reconnect_terminal_tab(
                                                                                    tab_id, window,
                                                                                    cx,
                                                                                );
                                                                            }
                                                                        },
                                                                    ))
                                                                    .child(
                                                                        h_flex()
                                                                            .items_center()
                                                                            .gap(px(6.))
                                                                            .child(theme::icon(
                                                                                IconName::RefreshCw,
                                                                                12.,
                                                                                theme::text_body(),
                                                                            ))
                                                                            .child(
                                                                                div()
                                                                                    .text_size(
                                                                                        px(11.5),
                                                                                    )
                                                                                    .font_medium()
                                                                                    .text_color(
                                                                                        theme::text_body(),
                                                                                    )
                                                                                    .child(
                                                                                        "重新连接",
                                                                                    ),
                                                                            ),
                                                                    ),
                                                                )
                                                            }),
                                                    ),
                                            )
                                        },
                                    ),
                            )
                            .test_support(),
                    )
                    .when_some(
                        live.filter(|tab| tab.command_drawer_open),
                        |this, tab| {
                            this.child(self.terminal_command_drawer(tab, pane_tab_id, cx))
                        },
                    ),
            )
            .child(
                h_flex()
                    .h(px(26.))
                    .flex_shrink_0()
                    .px(px(14.))
                    .gap(px(12.))
                    .items_center()
                    .bg(theme::terminal_bg())
                    .border_t_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        div()
                            .font_family(mono)
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child(endpoint.to_owned()),
                    )
                    .when_some(cwd, |this, cwd| {
                        this.child(
                            div()
                                .id(terminal_pane_element_id(
                                    "terminal-cwd-footer",
                                    pane_tab_id,
                                ))
                                .flex_shrink_0()
                                .max_w(px(260.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_family("monospace")
                                .text_size(px(10.))
                                .text_color(theme::text_faint())
                                .child(format!("cwd {cwd}"))
                                .test_support(),
                        )
                    })
                    .child(div().size(px(6.)).rounded(px(999.)).bg(footer_dot))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.))
                            .text_color(if footer_failed {
                                theme::danger()
                            } else {
                                theme::text_faint()
                            })
                            .child(footer_text),
                    )
                    .when(history_paused, |this| {
                        this.child(
                            div()
                                .id(terminal_pane_element_id(
                                    "terminal-history-paused-indicator",
                                    pane_tab_id,
                                ))
                                .flex_shrink_0()
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(theme::warning().opacity(0.12))
                                .text_size(px(10.))
                                .text_color(theme::warning())
                                .child("历史已暂停")
                                .test_support(),
                        )
                    })
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                div()
                                    .id(terminal_pane_element_id(
                                        "terminal-open-snippets",
                                        pane_tab_id,
                                    ))
                                    .h(px(20.))
                                    .px(px(6.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.enter_section(AppSection::Snippets, window, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(theme::text_faint())
                                            .child("快捷指令"),
                                    )
                                    .test_support(),
                            )
                            .child(
                                div()
                                    .id(terminal_pane_element_id(
                                        "terminal-open-logs",
                                        pane_tab_id,
                                    ))
                                    .h(px(20.))
                                    .px(px(6.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.enter_section(AppSection::Logs, window, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(theme::text_faint())
                                            .child("会话日志"),
                                    )
                                    .test_support(),
                            ),
                    )
                    .when(snapshot.display_offset > 0, |this| {
                        this.child(
                            h_flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .font_medium()
                                        .text_color(theme::accent())
                                        .child(format!(
                                            "回看 · 距最新 {} 行",
                                            snapshot.display_offset
                                        )),
                                )
                                .child(
                                    Button::new(terminal_pane_element_id(
                                        "terminal-scroll-bottom",
                                        pane_tab_id,
                                    ))
                                        .ghost()
                                        .h(px(22.))
                                        .px(px(6.))
                                        .rounded(px(5.))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.scroll_active_terminal_to_bottom(cx);
                                        }))
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(theme::text_body())
                                                .child("回到最新"),
                                        ),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl gpui::EntityInputHandler for OrbitShell {
    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        adjusted_range: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let units = self
            .terminal_layout
            .ime
            .text
            .encode_utf16()
            .collect::<Vec<_>>();
        if range.start > range.end || range.end > units.len() {
            return None;
        }
        *adjusted_range = Some(range.clone());
        String::from_utf16(&units[range]).ok()
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<gpui::UTF16Selection> {
        let length = self.terminal_layout.ime.text.encode_utf16().count();
        let cursor = self.terminal_layout.ime.cursor_utf16.min(length);
        Some(gpui::UTF16Selection {
            range: cursor..cursor,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        let length = self.terminal_layout.ime.text.encode_utf16().count();
        (length > 0).then_some(0..length)
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let text = std::mem::take(&mut self.terminal_layout.ime.text);
        if text.is_empty() {
            self.clear_terminal_ime();
            return;
        }
        self.commit_terminal_ime_text(&text, cx);
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text()
            && let Some(tab_id) = self.active_terminal
            && self.send_terminal_paste_text(tab_id, &text)
        {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_terminal_ime_text(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        new_text: &str,
        new_selected_range: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_id) = self.active_terminal.filter(|tab_id| {
            self.terminal_tabs.iter().any(|tab| {
                tab.id == *tab_id
                    && tab.auth_prompt.is_none()
                    && matches!(
                        tab.status,
                        TerminalStatus::Connected | TerminalStatus::Connecting
                    )
            })
        }) else {
            self.clear_terminal_ime();
            cx.notify();
            return;
        };
        if new_text.is_empty() || new_text.len() > 16 * 1024 {
            self.clear_terminal_ime();
            cx.notify();
            return;
        }
        let length = new_text.encode_utf16().count();
        self.terminal_layout.ime = TerminalImeState {
            tab_id: Some(tab_id),
            text: new_text.to_owned(),
            cursor_utf16: new_selected_range
                .map(|range| range.end.min(length))
                .unwrap_or(length),
        };
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let tab_id = self.terminal_layout.ime.tab_id?;
        let tab = self.terminal_tabs.iter().find(|tab| tab.id == tab_id)?;
        let bounds = tab.grid_bounds.get().unwrap_or(element_bounds);
        let cols = usize::from(tab.snapshot.size.cols);
        let rows = usize::from(tab.snapshot.size.rows);
        if cols == 0 || rows == 0 {
            return None;
        }
        let cursor_row = tab.snapshot.cursor.line
            + i32::try_from(tab.snapshot.display_offset).unwrap_or(i32::MAX);
        let row = usize::try_from(cursor_row.max(0))
            .unwrap_or(0)
            .min(rows.saturating_sub(1));
        let column = tab.snapshot.cursor.column.min(cols.saturating_sub(1));
        let mono = cx.theme().mono_font_family.clone();
        let font_size = self.terminal_font_size;
        let cell_width = mono_cell_width(mono.as_ref(), font_size).max(1.);
        let row_height = terminal_row_height_for_font(font_size).max(1.);
        let start = range.start.min(range.end);
        let width = range.end.saturating_sub(start).max(1) as f32 * cell_width;
        Some(gpui::Bounds {
            origin: gpui::point(
                bounds.origin.x + px((column as f32 + start as f32) * cell_width),
                bounds.origin.y + px(row as f32 * row_height),
            ),
            size: gpui::size(px(width), px(row_height)),
        })
    }

    fn character_index_for_point(
        &mut self,
        _: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.terminal_layout.ime.text.encode_utf16().count())
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        let Some(tab_id) = self.active_terminal else {
            return false;
        };
        self.terminal_tabs.iter().any(|tab| {
            tab.id == tab_id
                && tab.auth_prompt.is_none()
                && matches!(
                    tab.status,
                    TerminalStatus::Connected | TerminalStatus::Connecting
                )
        })
    }

    fn text_input_editable_range(
        &mut self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        let length = self.terminal_layout.ime.text.encode_utf16().count();
        Some(0..length)
    }
}

const LOCAL_TERMINAL_SETTINGS_KEY: &str = "ui.localTerminal";
const MAX_OUTPUT_TAIL_CHARS: usize = 2048;

fn terminal_form_field(label: &'static str, child: impl IntoElement) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(5.))
        .child(
            div()
                .text_size(px(10.5))
                .font_medium()
                .text_color(theme::text_muted())
                .child(label),
        )
        .child(child)
        .into_any_element()
}

fn read_terminal_custom_theme_fields(
    fields: &[Entity<InputState>; 20],
    cx: &App,
) -> Result<TerminalCustomTheme, String> {
    let mut values = [0u32; 20];
    for (index, field) in fields.iter().enumerate() {
        let raw = field.read(cx).value();
        values[index] = parse_terminal_hex_color(raw.as_ref())
            .map_err(|error| format!("{}: {error}", TERMINAL_CUSTOM_THEME_FIELD_LABELS[index]))?;
    }
    Ok(TerminalCustomTheme::from_values(values))
}

fn write_terminal_custom_theme_fields(
    fields: &[Entity<InputState>; 20],
    theme: TerminalCustomTheme,
    window: &mut Window,
    cx: &mut App,
) {
    for (field, value) in fields.iter().zip(theme.values()) {
        let value = terminal_color_hex_string(value);
        field.update(cx, |state, cx| state.set_value(value, window, cx));
    }
}

pub(super) fn load_terminal_layout(runtime: &NativeRuntime) -> TerminalLayoutState {
    let mut layout = TerminalLayoutState::default();
    if let Ok(settings) = runtime.settings_blocking() {
        layout.broadcast_input = settings
            .extra
            .get("ui.terminalBroadcast")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        layout.tabbar_vertical = settings
            .extra
            .get("ui.terminalTabbarVertical")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        layout.tabbar_collapsed = settings
            .extra
            .get("ui.terminalTabbarCollapsed")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let stored_custom_theme = settings
            .extra
            .get(TERMINAL_CUSTOM_THEME_SETTING_KEY)
            .and_then(|value| TerminalCustomTheme::from_json_value(value).ok());
        let stored_theme = settings
            .extra
            .get("ui.terminalTheme")
            .and_then(serde_json::Value::as_str)
            .and_then(TerminalThemeChoice::parse);
        let theme = match stored_theme {
            Some(TerminalThemeChoice::Custom) if stored_custom_theme.is_none() => {
                TerminalThemeChoice::Orbit
            }
            Some(theme) => theme,
            None => TerminalThemeChoice::Orbit,
        };
        layout.theme = theme;
        layout.persisted_theme = theme;
        layout.custom_theme = stored_custom_theme;
        layout.persisted_custom_theme = stored_custom_theme;
        let keywords = settings
            .extra
            .get(TERMINAL_KEYWORDS_SETTING_KEY)
            .and_then(|value| TerminalKeywordHighlights::from_json_value(value).ok())
            .unwrap_or_default();
        layout.keyword_highlights = keywords.clone();
        layout.persisted_keyword_highlights = keywords;
    }
    layout
}

pub(super) fn load_local_terminal_profile(runtime: &NativeRuntime) -> LocalTerminalProfile {
    runtime
        .settings_blocking()
        .ok()
        .and_then(|settings| {
            settings
                .extra
                .get(LOCAL_TERMINAL_SETTINGS_KEY)
                .and_then(local_terminal_profile_from_value)
        })
        .unwrap_or_default()
}

fn local_terminal_profile_from_value(value: &serde_json::Value) -> Option<LocalTerminalProfile> {
    let object = value.as_object()?;
    let shell = object
        .get("shell")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let cwd = object
        .get("cwd")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let args = object
        .get("args")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let env = object
        .get("env")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let entry = item.as_object()?;
                    let key = entry.get("key")?.as_str()?.to_owned();
                    let value = entry.get("value")?.as_str()?.to_owned();
                    let sensitive = entry
                        .get("sensitive")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(true);
                    Some(LocalEnvSetting {
                        key,
                        value,
                        sensitive,
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Some(LocalTerminalProfile {
        shell,
        cwd,
        args,
        env,
    })
}

fn local_terminal_profile_json(profile: &LocalTerminalProfile) -> serde_json::Value {
    let env = profile
        .env
        .iter()
        .map(|entry| {
            serde_json::json!({
                "key": entry.key,
                "value": entry.value,
                "sensitive": entry.sensitive,
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "shell": profile.shell,
        "cwd": profile.cwd,
        "args": profile.args,
        "env": env,
    })
}

pub(super) fn parse_local_terminal_args(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(super) fn parse_local_terminal_env(text: &str) -> Result<Vec<LocalEnvSetting>, String> {
    let mut env = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!(
                "环境变量第 {} 行缺少 '='（格式 KEY=value）",
                index + 1
            ));
        };
        let key = key.trim();
        if key.is_empty() || !valid_local_env_key(key) {
            return Err(format!(
                "环境变量第 {} 行名称无效（仅支持字母、数字与下划线）",
                index + 1
            ));
        }
        env.push(LocalEnvSetting {
            key: key.to_owned(),
            value: value.to_owned(),
            sensitive: true,
        });
    }
    Ok(env)
}

fn valid_local_env_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first == b'_' || first.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}

impl LocalTerminalProfile {
    fn to_local_shell_spec(&self) -> Result<LocalShellSpec, String> {
        let trimmed_shell = self.shell.trim();
        let mut spec = if trimmed_shell.is_empty() {
            detect_local_shell_spec()
                .map_err(|error| format!("无法探测本地 Shell ({}): {error}", error.code()))?
        } else {
            LocalShellSpec::new(trimmed_shell)
        };
        if !self.args.is_empty() {
            spec.args = self.args.clone();
        }
        let cwd = self.cwd.trim();
        if !cwd.is_empty() {
            spec.cwd = Some(PathBuf::from(cwd));
        }
        for entry in &self.env {
            let key = entry.key.trim();
            if !key.is_empty() {
                spec.env.insert(key.to_owned(), entry.value.clone());
            }
        }
        spec.validate().map_err(|error| error.to_string())?;
        Ok(spec)
    }
}

fn local_shell_display_name(program: &str) -> String {
    std::path::Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(program)
        .to_owned()
}

pub(super) fn fuzzy_terminal_command_suggestions(
    blocks: &[CommandBlock],
    query: &str,
) -> Vec<TerminalCommandSuggestion> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > MAX_COMMAND_QUERY_CHARS {
        return Vec::new();
    }
    let folded_query = terminal_ascii_fold(query);
    let mut seen = std::collections::HashSet::new();
    let mut suggestions = Vec::new();
    for (recency, block) in blocks.iter().rev().enumerate() {
        let command = block.command.trim();
        if command.is_empty() || block.command_truncated {
            continue;
        }
        let dedupe = terminal_ascii_fold(command);
        if !seen.insert(dedupe) {
            continue;
        }
        let Some((score, match_kind)) = fuzzy_match_command(&folded_query, command) else {
            continue;
        };
        suggestions.push(TerminalCommandSuggestion {
            block_id: block.id,
            command: command.to_owned(),
            cwd: block.cwd.clone(),
            status: block.status,
            started_at_ms: block.started_at_ms,
            match_kind,
            score,
            recency,
        });
    }
    suggestions.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.recency.cmp(&right.recency))
            .then_with(|| left.command.cmp(&right.command))
    });
    suggestions.truncate(MAX_COMMAND_SUGGESTIONS);
    suggestions
}

fn fuzzy_match_command(
    folded_query: &str,
    command: &str,
) -> Option<(i32, TerminalCommandMatchKind)> {
    let query_chars = folded_query.chars().collect::<Vec<_>>();
    if query_chars.is_empty() {
        return None;
    }
    let folded_command = terminal_ascii_fold(command);
    let command_chars = folded_command.chars().collect::<Vec<_>>();
    let boundaries = command_word_boundaries(command);
    let initials = command_chars
        .iter()
        .zip(boundaries.iter())
        .filter_map(|(character, boundary)| boundary.then_some(*character))
        .collect::<Vec<_>>();

    let mut best: Option<(i32, TerminalCommandMatchKind)> = None;
    let mut consider = |score: i32, kind: TerminalCommandMatchKind| {
        if best.is_none_or(|(current, _)| score > current) {
            best = Some((score, kind));
        }
    };

    if let Some(position) = folded_command.find(folded_query) {
        let at_boundary = position == 0
            || folded_command
                .get(..position)
                .and_then(|prefix| prefix.chars().next_back())
                .is_none_or(|character| !character.is_ascii_alphanumeric());
        let score = 1_200 + if at_boundary { 180 } else { 0 }
            - i32::try_from(position).unwrap_or(i32::MAX)
            - i32::try_from(command_chars.len().saturating_sub(query_chars.len()))
                .unwrap_or(i32::MAX);
        consider(score, TerminalCommandMatchKind::Exact);
    }

    if let Some(score) = fuzzy_initial_match_score(&query_chars, &initials) {
        consider(900 + score, TerminalCommandMatchKind::Initials);
    }
    if let Some(score) = fuzzy_boundary_match_score(&query_chars, &command_chars, &boundaries) {
        consider(760 + score, TerminalCommandMatchKind::WordBoundary);
    }
    if let Some(score) = fuzzy_subsequence_score(&query_chars, &command_chars, &boundaries) {
        consider(420 + score, TerminalCommandMatchKind::Subsequence);
    }
    best
}

fn command_word_boundaries(command: &str) -> Vec<bool> {
    let mut boundaries = Vec::new();
    let mut previous: Option<char> = None;
    for character in command.chars() {
        let alphanumeric = character.is_alphanumeric();
        let previous_alphanumeric = previous.is_some_and(char::is_alphanumeric);
        let camel_boundary = previous
            .zip(Some(character))
            .is_some_and(|(previous, current)| previous.is_lowercase() && current.is_uppercase());
        boundaries.push(alphanumeric && (!previous_alphanumeric || camel_boundary));
        previous = Some(character);
    }
    boundaries
}

fn fuzzy_initial_match_score(query: &[char], initials: &[char]) -> Option<i32> {
    let mut matched_positions = Vec::new();
    let mut cursor = 0usize;
    for character in query {
        let position = initials
            .iter()
            .enumerate()
            .skip(cursor)
            .find_map(|(index, candidate)| (*candidate == *character).then_some(index))?;
        matched_positions.push(position);
        cursor = position + 1;
    }
    let first = *matched_positions.first()?;
    let last = *matched_positions.last()?;
    let gaps = matched_positions
        .windows(2)
        .map(|pair| pair[1].saturating_sub(pair[0] + 1))
        .sum::<usize>();
    Some(
        220 + i32::try_from(matched_positions.len()).unwrap_or(0) * 24
            - i32::try_from(first).unwrap_or(i32::MAX)
            - i32::try_from(gaps).unwrap_or(i32::MAX) * 8
            - i32::try_from(initials.len().saturating_sub(last + 1)).unwrap_or(i32::MAX) / 4,
    )
}

fn fuzzy_boundary_match_score(
    query: &[char],
    command: &[char],
    boundaries: &[bool],
) -> Option<i32> {
    let mut matched_positions = Vec::new();
    let mut cursor = 0usize;
    for character in query {
        let position = command
            .iter()
            .zip(boundaries.iter())
            .enumerate()
            .skip(cursor)
            .find_map(|(index, (candidate, boundary))| {
                (*boundary && *candidate == *character).then_some(index)
            })?;
        matched_positions.push(position);
        cursor = position + 1;
    }
    let gaps = matched_positions
        .windows(2)
        .map(|pair| pair[1].saturating_sub(pair[0] + 1))
        .sum::<usize>();
    let first = *matched_positions.first()?;
    Some(
        120 + i32::try_from(matched_positions.len()).unwrap_or(0) * 16
            - i32::try_from(first).unwrap_or(i32::MAX) * 2
            - i32::try_from(gaps).unwrap_or(i32::MAX) * 6,
    )
}

fn fuzzy_subsequence_score(query: &[char], command: &[char], boundaries: &[bool]) -> Option<i32> {
    if query.len() > command.len() {
        return None;
    }
    let mut query_index = 0usize;
    let mut previous_match: Option<usize> = None;
    let mut score = 0i32;
    for (index, character) in command.iter().enumerate() {
        let Some(expected) = query.get(query_index) else {
            break;
        };
        if character != expected {
            continue;
        }
        score += 12;
        if boundaries.get(index).copied().unwrap_or(false) {
            score += 14;
        }
        if index == 0 {
            score += 8;
        }
        if let Some(previous) = previous_match {
            let gap = index.saturating_sub(previous + 1);
            score -= i32::try_from(gap).unwrap_or(i32::MAX) * 3;
            if gap == 0 {
                score += 12;
            }
        } else {
            score -= i32::try_from(index).unwrap_or(i32::MAX) * 2;
        }
        previous_match = Some(index);
        query_index += 1;
    }
    if query_index == query.len() {
        Some(score)
    } else {
        None
    }
}

fn rerun_latest_command_in_tab(live: &mut LiveTerminal) -> Result<(), &'static str> {
    let Some(block_id) = live
        .snapshot
        .command_blocks
        .iter()
        .rev()
        .find(|block| !block.command.trim().is_empty())
        .map(|block| block.id)
    else {
        return Err("没有可重跑的命令块");
    };
    rerun_history_command_in_tab(live, block_id).map(|_| ())
}

fn terminal_command_history_sensitive(live: &LiveTerminal) -> bool {
    live.emulator.history_paused() || live.sensitive_prompt_active || live.auth_prompt.is_some()
}

fn rerun_history_command_in_tab(
    live: &mut LiveTerminal,
    block_id: u64,
) -> Result<String, &'static str> {
    if terminal_command_history_sensitive(live) {
        return Err("敏感暂停期间已隐藏并禁止运行历史命令，请先继续记录");
    }
    if live.kind == TerminalKind::Telnet {
        return Err("Telnet 没有 OSC 命令块集成，不能重跑历史命令");
    }
    if !matches!(
        live.status,
        TerminalStatus::Connected | TerminalStatus::Connecting
    ) {
        return Err("当前会话未连接，无法重跑命令");
    }
    let Some(block) = live
        .snapshot
        .command_blocks
        .iter()
        .find(|block| block.id == block_id)
    else {
        return Err("所选历史命令块已不存在");
    };
    if block.command.trim().is_empty() {
        return Err("所选历史命令为空，无法重跑");
    }
    if block.command_truncated {
        return Err("所选命令块已截断，无法安全重跑");
    }
    let command = block.command.clone();
    let payload = format!("{command}\r");
    snap_terminal_to_bottom(live);
    if !live.send_input(payload.clone().into_bytes()) {
        live.pending_commands.push(payload);
    }
    Ok(command)
}

fn terminal_command_block_card(
    block: &CommandBlock,
    active: bool,
    pane_tab_id: Option<u64>,
    cx: &mut Context<OrbitShell>,
) -> AnyElement {
    let key = block.id.to_string();
    let command = if block.command.is_empty() {
        "(等待输入)".to_owned()
    } else {
        command_preview(&block.command, 360)
    };
    let (status_label, status_tone) = command_status_style(block.status);
    let copy_command = block.command.clone();
    let copy_output = block.output.clone();
    let command_key = key.clone();
    let output_key = key.clone();
    let output_preview = if block.output.is_empty() {
        None
    } else {
        Some(command_output_preview(&block.output, 280))
    };
    let card_id = if active {
        format!("terminal-command-active-{key}")
    } else {
        format!("terminal-command-block-{key}")
    };
    v_flex()
        .id(terminal_pane_element_id(&card_id, pane_tab_id))
        .w_full()
        .flex_shrink_0()
        .gap(px(6.))
        .p(px(9.))
        .rounded(px(8.))
        .bg(if active {
            theme::surface_hover()
        } else {
            theme::surface_raised()
        })
        .border_1()
        .border_color(if active {
            theme::accent().opacity(0.35)
        } else {
            theme::hairline_soft()
        })
        .test_support()
        .child(
            h_flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family("monospace")
                        .text_size(px(11.))
                        .text_color(theme::text_strong())
                        .child(command),
                )
                .child(
                    div()
                        .id(terminal_pane_element_id(
                            &format!("terminal-command-status-{key}"),
                            pane_tab_id,
                        ))
                        .flex_shrink_0()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(status_tone.opacity(0.14))
                        .text_size(px(9.5))
                        .font_medium()
                        .text_color(status_tone)
                        .child(status_label),
                ),
        )
        .when_some(output_preview, |this, output| {
            this.child(
                div()
                    .id(terminal_pane_element_id(
                        &format!("terminal-command-output-preview-{key}"),
                        pane_tab_id,
                    ))
                    .w_full()
                    .max_h(px(76.))
                    .overflow_hidden()
                    .rounded(px(5.))
                    .bg(theme::terminal_bg())
                    .px(px(7.))
                    .py(px(5.))
                    .font_family("monospace")
                    .text_size(px(10.))
                    .text_color(theme::text_muted())
                    .child(output),
            )
        })
        .child(
            h_flex()
                .items_center()
                .gap(px(6.))
                .flex_wrap()
                .child(
                    div()
                        .text_size(px(9.5))
                        .text_color(theme::text_faint())
                        .child(format!("cwd {}", block.cwd.as_deref().unwrap_or("未知"))),
                )
                .child(
                    div()
                        .text_size(px(9.5))
                        .text_color(theme::text_faint())
                        .child(format_command_time(block.started_at_ms)),
                )
                .when_some(block.exit_code, |this, code| {
                    this.child(
                        div()
                            .text_size(px(9.5))
                            .text_color(status_tone)
                            .child(format!("exit {code}")),
                    )
                })
                .when(block.command_truncated, |this| {
                    this.child(
                        div()
                            .id(terminal_pane_element_id(
                                &format!("terminal-command-command-truncated-{key}"),
                                pane_tab_id,
                            ))
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(theme::warning().opacity(0.14))
                            .text_size(px(9.))
                            .text_color(theme::warning())
                            .child("命令已截断")
                            .test_support(),
                    )
                })
                .when(block.output_truncated, |this| {
                    this.child(
                        div()
                            .id(terminal_pane_element_id(
                                &format!("terminal-command-output-truncated-{key}"),
                                pane_tab_id,
                            ))
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(theme::warning().opacity(0.14))
                            .text_size(px(9.))
                            .text_color(theme::warning())
                            .child("输出已截断")
                            .test_support(),
                    )
                }),
        )
        .child(
            h_flex()
                .items_center()
                .justify_end()
                .gap(px(4.))
                .child(
                    div()
                        .id(terminal_pane_element_id(
                            &format!("terminal-command-copy-command-{command_key}"),
                            pane_tab_id,
                        ))
                        .h(px(22.))
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .hover(|style| style.bg(theme::surface_hover()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_command.clone()));
                            this.model.activity = format!(
                                "已复制命令块命令（{} 字符）",
                                copy_command.chars().count()
                            );
                            cx.notify();
                        }))
                        .child(theme::icon(IconName::Copy, 10., theme::text_faint()))
                        .child(
                            div()
                                .text_size(px(9.5))
                                .text_color(theme::text_muted())
                                .child("复制命令"),
                        )
                        .test_support(),
                )
                .child(
                    div()
                        .id(terminal_pane_element_id(
                            &format!("terminal-command-copy-output-{output_key}"),
                            pane_tab_id,
                        ))
                        .h(px(22.))
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .hover(|style| style.bg(theme::surface_hover()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if copy_output.is_empty() {
                                this.model.activity = "该命令块没有可复制的输出".to_owned();
                            } else {
                                let count = copy_output.chars().count();
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_output.clone(),
                                ));
                                this.model.activity = format!("已复制命令块输出（{count} 字符）");
                            }
                            cx.notify();
                        }))
                        .child(theme::icon(IconName::Copy, 10., theme::text_faint()))
                        .child(
                            div()
                                .text_size(px(9.5))
                                .text_color(theme::text_muted())
                                .child("复制输出"),
                        )
                        .test_support(),
                ),
        )
        .into_any_element()
}

fn command_status_style(status: CommandBlockStatus) -> (&'static str, Hsla) {
    match status {
        CommandBlockStatus::Succeeded => ("成功", theme::success()),
        CommandBlockStatus::Failed => ("失败", theme::danger()),
        CommandBlockStatus::Interrupted => ("已中断", theme::warning()),
        CommandBlockStatus::Aborted => ("已中止", theme::warning()),
        CommandBlockStatus::Unknown => ("未知", theme::text_muted()),
        CommandBlockStatus::Prompt => ("提示符", theme::text_muted()),
        CommandBlockStatus::Input => ("输入中", theme::accent()),
        CommandBlockStatus::Running => ("执行中", theme::accent()),
    }
}

fn command_preview(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut preview = text.chars().take(max_chars).collect::<String>();
    preview.push('…');
    preview
}

fn command_output_preview(text: &str, max_chars: usize) -> String {
    let total_lines = text.lines().count();
    let mut preview = text.lines().take(4).collect::<Vec<_>>().join("\n");
    if total_lines > 4 {
        preview.push_str("\n…");
    }
    command_preview(&preview, max_chars)
}

fn format_command_time(ms: i64) -> String {
    let seconds = ms.div_euclid(1000).rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02} UTC",
        seconds / 3600,
        (seconds % 3600) / 60,
        seconds % 60
    )
}

fn append_terminal_output_tail(tail: &mut String, chunk: &str) {
    tail.push_str(chunk);
    let count = tail.chars().count();
    if count > MAX_OUTPUT_TAIL_CHARS
        && let Some((index, _)) = tail.char_indices().nth(count - MAX_OUTPUT_TAIL_CHARS)
    {
        tail.drain(..index);
    }
}

pub(super) fn feed_terminal_output_with_history_guard(
    emulator: &mut TerminalEmulator,
    output_tail: &mut String,
    sensitive_prompt_active: &mut bool,
    cleaned: &str,
    raw: &[u8],
) {
    append_terminal_output_tail(output_tail, cleaned);
    let active_line = output_tail
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_owned();
    if terminal_output_requests_sensitive_pause(&active_line) {
        if !emulator.history_paused() {
            emulator.set_sensitive_prompt(true);
            *sensitive_prompt_active = true;
        }
    } else if *sensitive_prompt_active && terminal_line_is_shell_prompt(&active_line) {
        emulator.set_sensitive_prompt(false);
        *sensitive_prompt_active = false;
    }
    emulator.feed(raw);
}

pub(super) fn terminal_output_requests_sensitive_pause(line: &str) -> bool {
    let line = line.trim_end();
    if line.is_empty() || line.chars().count() > 240 {
        return false;
    }
    let lower = line.to_ascii_lowercase();
    let Some(stem) = lower.strip_suffix(':').or_else(|| lower.strip_suffix('：')) else {
        return false;
    };
    let contains_pin = stem.contains(" pin")
        || stem.starts_with("pin")
        || stem.contains("(pin")
        || stem.contains("pin:");
    contains_pin
        || stem.contains("password")
        || stem.contains("passphrase")
        || stem.contains("verification code")
        || stem.contains("one-time password")
        || stem.contains("one time password")
        || stem.contains("otp")
        || stem.contains("token")
        || stem.contains("密码")
        || stem.contains("口令")
        || stem.contains("验证码")
        || stem.contains("安全码")
}

pub(super) fn terminal_line_is_shell_prompt(line: &str) -> bool {
    let trimmed = line.trim_end();
    let Some(last) = trimmed.chars().last() else {
        return false;
    };
    if !matches!(last, '$' | '#' | '%' | '>') {
        return false;
    }
    trimmed.split_whitespace().any(|token| {
        let mut parts = token.split('@');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(user), Some(host), None) => !user.is_empty() && !host.is_empty(),
            _ => false,
        }
    })
}

pub(super) fn demo_terminal_snapshot() -> TerminalSnapshot {
    let mut terminal = TerminalEmulator::new(TerminalConfig {
        size: TerminalSize::new(100, 18).expect("terminal size"),
        scrollback: 2_000,
    })
    .expect("terminal");
    terminal.feed(
        concat!(
            "\x1b[32mops@edge-gateway-01\x1b[0m:~$ uname -a\r\n",
            "Linux edge-gateway-01 6.8.0-orbitdesk #1 SMP x86_64 GNU/Linux\r\n",
            "\x1b[32mops@edge-gateway-01\x1b[0m:~$ systemctl --failed\r\n",
            "  UNIT LOAD ACTIVE SUB DESCRIPTION\r\n",
            "0 loaded units listed.\r\n",
            "\x1b[32mops@edge-gateway-01\x1b[0m:~$ docker ps --format 'table {{.Names}}\\t{{.Status}}'\r\n",
            "NAMES              STATUS\r\n",
            "gateway-proxy      Up 18 days\r\n",
            "metrics-agent      Up 18 days\r\n",
            "\x1b[32mops@edge-gateway-01\x1b[0m:~$ df -h /\r\n",
            "Filesystem      Size  Used Avail Use% Mounted on\r\n",
            "/dev/vda1        80G   31G   49G  39% /\r\n",
            "\x1b[32mops@edge-gateway-01\x1b[0m:~$ _",
        )
        .as_bytes(),
    );
    terminal.snapshot()
}

pub(super) fn telnet_demo_output() -> &'static [u8] {
    concat!(
        "\x1b[36mOrbitDesk · Telnet 演示会话（预览模式，不连接真实主机）\x1b[0m\r\n",
        "Legacy console gateway · Telnet/23\r\n\r\n",
        "login: demo\r\n",
        "Password: \r\n",
        "\r\n",
        "Welcome to the Telnet preview.\r\n",
        "This session is rendered by the native terminal emulator without OSC command integration.\r\n",
        "Use the file workbench for FTP/FTPS hosts; Telnet is text interaction only.\r\n",
        "\r\n",
        "demo@legacy-console:~$ _"
    )
    .as_bytes()
}

pub(super) fn demo_telnet_snapshot() -> TerminalSnapshot {
    let mut terminal = TerminalEmulator::new(TerminalConfig {
        size: TerminalSize::new(100, 18).expect("terminal size"),
        scrollback: 2_000,
    })
    .expect("terminal");
    terminal.feed(telnet_demo_output());
    terminal.snapshot()
}

pub(super) const MAX_SESSION_LOG_BYTES: usize = 200_000;

/// Turns raw terminal output into plain text for the session log: strips CSI/OSC
/// escape sequences, applies carriage-return line overwrites and backspaces.
pub(super) fn clean_terminal_output(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    for next in chars.by_ref() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                Some('(') | Some(')') | Some('*') | Some('+') => {
                    chars.next();
                }
                _ => {}
            },
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    let line_start = output.rfind('\n').map_or(0, |index| index + 1);
                    output.truncate(line_start);
                }
            }
            '\u{8}' => {
                if !output.is_empty() && !output.ends_with('\n') {
                    output.pop();
                }
            }
            '\u{7}' | '\u{b}' | '\u{c}' => {}
            other => output.push(other),
        }
    }
    output
}

pub(super) fn push_bounded_session_log(
    log: &mut String,
    chunk: &str,
    truncated: &mut bool,
) -> usize {
    if chunk.is_empty() {
        return 0;
    }
    log.push_str(chunk);
    if log.len() > MAX_SESSION_LOG_BYTES {
        let mut cut = log.len() - MAX_SESSION_LOG_BYTES;
        while !log.is_char_boundary(cut) {
            cut += 1;
        }
        let removed_chars = log[..cut].chars().count();
        log.drain(..cut);
        *truncated = true;
        return removed_chars;
    }
    0
}

pub(super) fn snapshot_plain_text(snapshot: &TerminalSnapshot) -> String {
    let columns = usize::from(snapshot.size.cols);
    let rows = usize::from(snapshot.size.rows);
    let mut lines = Vec::with_capacity(rows);
    for row in 0..rows {
        let mut line = String::new();
        for column in 0..columns {
            let Some(cell) = snapshot.cell(row, column) else {
                break;
            };
            if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                continue;
            }
            line.push(if cell.character == '\0' {
                ' '
            } else {
                cell.character
            });
            line.extend(cell.zerowidth.iter());
        }
        lines.push(line.trim_end().to_owned());
    }
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

pub(super) fn terminal_size_for_window(
    window: &Window,
    sidebar_width: f32,
    font_size: f32,
) -> (u16, u16) {
    let bounds = window.bounds();
    let available_width = f32::from(bounds.size.width) - sidebar_width - 8.0 - 44.0 - 32.0;
    let available_height = f32::from(bounds.size.height)
        - 40.0
        - 8.0
        - 34.0
        - 26.0
        - 32.0
        - theme::density_value(58., 66.);
    let cell_width = font_size * 0.608;
    let row_height = terminal_row_height_for_font(font_size);
    let cols = ((available_width / cell_width).floor() as i64).clamp(40, 240) as u16;
    let rows = ((available_height / row_height).floor() as i64).clamp(6, 80) as u16;
    (cols, rows)
}

pub(super) fn terminal_row_height_for_font(font_size: f32) -> f32 {
    (font_size * 1.68).round().max(14.0)
}

pub(super) fn new_terminal_emulator(
    cols: u16,
    rows: u16,
) -> Option<(TerminalEmulator, TerminalSnapshot)> {
    let size = TerminalSize::new(cols, rows).ok()?;
    let emulator = TerminalEmulator::new(TerminalConfig {
        size,
        scrollback: 10_000,
    })
    .ok()?;
    let snapshot = emulator.snapshot();
    Some((emulator, snapshot))
}

pub(super) fn snap_terminal_to_bottom(live: &mut LiveTerminal) {
    live.selection = None;
    if live.snapshot.display_offset == 0 {
        return;
    }
    live.emulator.scroll_to_bottom();
    live.scroll_remainder = 0.;
    live.snapshot = live.emulator.snapshot();
}

const MAX_TERMINAL_AUTH_ANSWER_BYTES: usize = 4_096;

fn terminal_auth_char_index(text: &str, cursor: usize) -> usize {
    text.char_indices()
        .nth(cursor)
        .map_or(text.len(), |(index, _)| index)
}

fn insert_terminal_auth_answer(answer: &mut SecretString, cursor: &mut usize, character: char) {
    if character.is_control()
        || answer.expose().len().saturating_add(character.len_utf8())
            > MAX_TERMINAL_AUTH_ANSWER_BYTES
    {
        return;
    }
    let count = answer.expose().chars().count();
    let index = terminal_auth_char_index(answer.expose(), (*cursor).min(count));
    let mut updated = answer.expose().to_owned();
    updated.insert(index, character);
    *answer = SecretString::from(updated);
    *cursor = (*cursor + 1).min(count + 1);
}

fn remove_terminal_auth_answer_before(answer: &mut SecretString, cursor: &mut usize) {
    let count = answer.expose().chars().count();
    let cursor_index = (*cursor).min(count);
    if cursor_index == 0 {
        *cursor = 0;
        return;
    }
    let end = terminal_auth_char_index(answer.expose(), cursor_index);
    let start = terminal_auth_char_index(answer.expose(), cursor_index - 1);
    let mut updated = answer.expose().to_owned();
    updated.drain(start..end);
    *answer = SecretString::from(updated);
    *cursor = cursor_index - 1;
}

fn remove_terminal_auth_answer_at(answer: &mut SecretString, cursor: &mut usize) {
    let count = answer.expose().chars().count();
    let cursor_index = (*cursor).min(count);
    if cursor_index >= count {
        *cursor = count;
        return;
    }
    let start = terminal_auth_char_index(answer.expose(), cursor_index);
    let end = terminal_auth_char_index(answer.expose(), cursor_index + 1);
    let mut updated = answer.expose().to_owned();
    updated.drain(start..end);
    *answer = SecretString::from(updated);
    *cursor = cursor_index;
}

pub(super) fn terminal_bytes_for_keystroke(
    keystroke: &Keystroke,
    application_cursor: bool,
) -> Option<Vec<u8>> {
    let modifiers = keystroke.modifiers;
    let key = keystroke.key.as_str();
    let lower = key.to_ascii_lowercase();

    if modifiers.control && !modifiers.alt {
        let control = match lower.as_str() {
            "space" | "@" | "2" => Some(0x00),
            "[" | "3" => Some(0x1b),
            "\\" | "4" => Some(0x1c),
            "]" | "5" => Some(0x1d),
            "^" | "6" => Some(0x1e),
            "_" | "-" | "7" => Some(0x1f),
            "?" | "/" | "8" => Some(0x7f),
            _ if lower.len() == 1 => {
                let byte = lower.as_bytes()[0];
                byte.is_ascii_lowercase().then_some(byte - b'a' + 1)
            }
            _ => None,
        };
        if let Some(byte) = control {
            return Some(vec![byte]);
        }
    }

    let arrow_prefix: &[u8] = if application_cursor {
        b"\x1bO"
    } else {
        b"\x1b["
    };
    match lower.as_str() {
        "enter" => return Some(vec![b'\r']),
        "backspace" => return Some(vec![0x7f]),
        "tab" if modifiers.shift => return Some(b"\x1b[Z".to_vec()),
        "tab" => return Some(vec![b'\t']),
        "escape" => return Some(vec![0x1b]),
        "delete" => return Some(b"\x1b[3~".to_vec()),
        "insert" => return Some(b"\x1b[2~".to_vec()),
        "up" => return Some([arrow_prefix, b"A"].concat()),
        "down" => return Some([arrow_prefix, b"B"].concat()),
        "right" => return Some([arrow_prefix, b"C"].concat()),
        "left" => return Some([arrow_prefix, b"D"].concat()),
        "home" => return Some(b"\x1b[H".to_vec()),
        "end" => return Some(b"\x1b[F".to_vec()),
        "pageup" => return Some(b"\x1b[5~".to_vec()),
        "pagedown" => return Some(b"\x1b[6~".to_vec()),
        "f1" => return Some(b"\x1bOP".to_vec()),
        "f2" => return Some(b"\x1bOQ".to_vec()),
        "f3" => return Some(b"\x1bOR".to_vec()),
        "f4" => return Some(b"\x1bOS".to_vec()),
        "f5" => return Some(b"\x1b[15~".to_vec()),
        "f6" => return Some(b"\x1b[17~".to_vec()),
        "f7" => return Some(b"\x1b[18~".to_vec()),
        "f8" => return Some(b"\x1b[19~".to_vec()),
        "f9" => return Some(b"\x1b[20~".to_vec()),
        "f10" => return Some(b"\x1b[21~".to_vec()),
        "f11" => return Some(b"\x1b[23~".to_vec()),
        "f12" => return Some(b"\x1b[24~".to_vec()),
        _ => {}
    }

    if let Some(text) = keystroke.key_char.as_deref()
        && !text.is_empty()
    {
        if modifiers.control {
            return None;
        }
        if modifiers.alt && text == key {
            let mut bytes = vec![0x1b];
            bytes.extend_from_slice(text.as_bytes());
            return Some(bytes);
        }
        return Some(text.as_bytes().to_vec());
    }
    None
}

fn terminal_point_in_bounds(
    bounds: Bounds<Pixels>,
    position: Point<Pixels>,
    snapshot: &TerminalSnapshot,
    cell_width: f32,
    row_height: f32,
) -> Option<(usize, usize)> {
    let columns = usize::from(snapshot.size.cols);
    let rows = usize::from(snapshot.size.rows);
    if columns == 0 || rows == 0 || cell_width <= 0. || bounds.size.width <= px(0.) {
        return None;
    }
    let x = (position.x - bounds.origin.x).as_f32();
    let y = (position.y - bounds.origin.y).as_f32();
    if x < 0. || y < 0. || x >= bounds.size.width.as_f32() || y >= bounds.size.height.as_f32() {
        return None;
    }
    let row = ((y / row_height).floor() as usize).min(rows - 1);
    let column = ((x / cell_width).floor() as usize).min(columns - 1);
    Some((row, column))
}

pub(super) fn terminal_hyperlink_from_snapshot(
    snapshot: &TerminalSnapshot,
    row: usize,
    column: usize,
) -> Option<String> {
    let hyperlink = snapshot.cell(row, column)?.hyperlink.as_deref()?.trim();
    let lower = hyperlink.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")).then(|| hyperlink.to_owned())
}

fn terminal_selection_overlays(
    selection: TerminalSelection,
    snapshot: &TerminalSnapshot,
    cell_width: f32,
    row_height: f32,
) -> Vec<AnyElement> {
    let rows = usize::from(snapshot.size.rows);
    let columns = usize::from(snapshot.size.cols);
    if rows == 0 || columns == 0 {
        return Vec::new();
    }
    let (start, end) = selection.ordered();
    let start_row = start.0.min(rows - 1);
    let end_row = end.0.min(rows - 1);
    (start_row..=end_row)
        .map(|row| {
            let first = if row == start_row {
                start.1.min(columns - 1)
            } else {
                0
            };
            let last = if row == end_row {
                end.1.min(columns - 1)
            } else {
                columns - 1
            };
            let width = (last.saturating_sub(first) + 1) as f32 * cell_width;
            div()
                .absolute()
                .left(px(first as f32 * cell_width))
                .top(px(row as f32 * row_height))
                .w(px(width))
                .h(px(row_height - 1.))
                .rounded(px(2.))
                .bg(theme::accent().opacity(0.18))
                .into_any_element()
        })
        .collect()
}

fn terminal_search_overlays(
    matches: &[TerminalSearchMatch],
    active: Option<usize>,
    snapshot: &TerminalSnapshot,
    cell_width: f32,
    row_height: f32,
) -> Vec<AnyElement> {
    let rows = i32::from(snapshot.size.rows);
    let columns = usize::from(snapshot.size.cols);
    let display_offset = i32::try_from(snapshot.display_offset).unwrap_or(i32::MAX);
    matches
        .iter()
        .enumerate()
        .filter_map(|(index, search_match)| {
            let row = search_match.line.checked_add(display_offset)?;
            if row < 0 || row >= rows || search_match.column >= columns {
                return None;
            }
            let width = search_match.width.min(columns - search_match.column);
            let tone = if active == Some(index) {
                theme::warning()
            } else {
                theme::accent()
            };
            Some(
                div()
                    .absolute()
                    .left(px(search_match.column as f32 * cell_width))
                    .top(px(row as f32 * row_height))
                    .w(px(width as f32 * cell_width))
                    .h(px(row_height - 1.))
                    .rounded(px(2.))
                    .bg(tone.opacity(if active == Some(index) { 0.35 } else { 0.20 }))
                    .into_any_element(),
            )
        })
        .collect()
}

pub(super) fn terminal_lines(
    snapshot: &TerminalSnapshot,
    mono: &SharedString,
    font_size: f32,
    row_height: f32,
    palette: TerminalPalette,
) -> Vec<AnyElement> {
    let rows = usize::from(snapshot.size.rows);
    let cols = usize::from(snapshot.size.cols);
    let cell_width = mono_cell_width(mono.as_ref(), font_size);
    let mut lines = Vec::with_capacity(rows);
    for row in 0..rows {
        let mut children: Vec<AnyElement> = Vec::new();

        // Background spans (explicit ANSI background or reverse video). They
        // cover spaces too, which is what vim/htop/tmux status lines need.
        let mut column = 0usize;
        while column < cols {
            let Some(cell) = snapshot.cell(row, column) else {
                break;
            };
            let Some(background) = terminal_cell_background(cell, palette) else {
                column += 1;
                continue;
            };
            let start = column;
            while column < cols {
                let Some(next) = snapshot.cell(row, column) else {
                    break;
                };
                if terminal_cell_background(next, palette) != Some(background) {
                    break;
                }
                column += 1;
            }
            children.push(
                div()
                    .absolute()
                    .left(px(start as f32 * cell_width))
                    .top(px(0.))
                    .w(px((column - start) as f32 * cell_width))
                    .h(px(row_height))
                    .bg(background)
                    .into_any_element(),
            );
        }

        // Foreground text runs. GPUI collapses whitespace, so everything is
        // positioned by terminal column instead of flex flow.
        let mut column = 0usize;
        while column < cols {
            let Some(cell) = snapshot.cell(row, column) else {
                break;
            };
            if normalized_cell_char(cell) == ' '
                || cell.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                || cell.flags.contains(CellFlags::HIDDEN)
            {
                column += 1;
                continue;
            }
            let style = terminal_cell_style(cell, palette);
            let start = column;
            let mut text = String::new();
            while column < cols {
                let Some(next) = snapshot.cell(row, column) else {
                    break;
                };
                let character = normalized_cell_char(next);
                if character == ' ' || terminal_cell_style(next, palette) != style {
                    break;
                }
                if !next.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                    && !next.flags.contains(CellFlags::HIDDEN)
                {
                    text.push(character);
                    text.extend(next.zerowidth.iter());
                }
                column += 1;
            }
            let mut run = div()
                .absolute()
                .left(px(start as f32 * cell_width))
                .top(px(0.))
                .h(px(row_height))
                .flex()
                .items_center()
                .font_family(mono.clone())
                .text_size(px(font_size))
                .text_color(style.foreground)
                .whitespace_nowrap();
            if style.bold {
                run = run.font_weight(FontWeight(700.));
            }
            if style.italic {
                run = run.italic();
            }
            if style.underline {
                run = run.underline();
            }
            children.push(run.child(text).into_any_element());
        }
        lines.push(
            div()
                .relative()
                .w_full()
                .h(px(row_height))
                .flex_shrink_0()
                .children(children)
                .into_any_element(),
        );
    }
    lines
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TerminalKeywordSpan {
    pub(super) row: usize,
    pub(super) column: usize,
    pub(super) width: usize,
}

pub(super) fn find_terminal_keyword_spans(
    snapshot: &TerminalSnapshot,
    keywords: &[String],
) -> Vec<TerminalKeywordSpan> {
    let rows = usize::from(snapshot.size.rows);
    let cols = usize::from(snapshot.size.cols);
    let folded_keywords = keywords
        .iter()
        .take(MAX_TERMINAL_KEYWORDS)
        .map(|keyword| keyword.trim())
        .filter(|keyword| !keyword.is_empty())
        .map(terminal_ascii_fold)
        .collect::<Vec<_>>();
    if folded_keywords.is_empty() || rows == 0 || cols == 0 {
        return Vec::new();
    }
    let mut spans = Vec::new();
    for row in 0..rows {
        let mut text = String::new();
        let mut char_byte_starts = Vec::new();
        let mut characters = Vec::new();
        for column in 0..cols {
            let Some(cell) = snapshot.cell(row, column) else {
                break;
            };
            if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                || cell.flags.contains(CellFlags::HIDDEN)
            {
                continue;
            }
            let character = normalized_cell_char(cell);
            char_byte_starts.push(text.len());
            text.push(character);
            characters.push((
                column,
                1 + usize::from(cell.flags.contains(CellFlags::WIDE_CHAR)),
            ));
        }
        if text.is_empty() {
            continue;
        }
        let folded_row = terminal_ascii_fold(&text);
        for keyword in &folded_keywords {
            if keyword.len() > folded_row.len() {
                continue;
            }
            let mut search_from = 0usize;
            while let Some(relative) = folded_row[search_from..].find(keyword) {
                let byte_start = search_from + relative;
                let byte_end = byte_start + keyword.len();
                let start_character = char_byte_starts
                    .partition_point(|offset| *offset <= byte_start)
                    .saturating_sub(1);
                let end_character = char_byte_starts.partition_point(|offset| *offset < byte_end);
                if start_character < end_character
                    && let (Some(start), Some(end)) = (
                        characters.get(start_character),
                        characters.get(end_character.saturating_sub(1)),
                    )
                {
                    let end_column = end.0.saturating_add(end.1);
                    let width = end_column.saturating_sub(start.0);
                    if width > 0 {
                        spans.push(TerminalKeywordSpan {
                            row,
                            column: start.0,
                            width,
                        });
                    }
                }
                search_from = byte_end;
                if search_from >= folded_row.len() {
                    break;
                }
            }
        }
    }
    spans.sort_by_key(|span| (span.row, span.column, span.width));
    let mut merged = Vec::new();
    for span in spans {
        if merged.last().is_some_and(|last: &TerminalKeywordSpan| {
            last.row == span.row && span.column < last.column.saturating_add(last.width)
        }) {
            continue;
        }
        merged.push(span);
        if merged.len() >= MAX_TERMINAL_KEYWORD_OVERLAYS {
            break;
        }
    }
    merged
}

fn terminal_keyword_overlays(
    snapshot: &TerminalSnapshot,
    highlights: &TerminalKeywordHighlights,
    cell_width: f32,
    row_height: f32,
    id_prefix: &str,
) -> Vec<AnyElement> {
    let tone = trigger_highlight_color(&highlights.color);
    find_terminal_keyword_spans(snapshot, &highlights.keywords)
        .into_iter()
        .enumerate()
        .map(|(index, span)| {
            div()
                .id(format!("{id_prefix}-{index}"))
                .absolute()
                .left(px(span.column as f32 * cell_width))
                .top(px(span.row as f32 * (row_height + 1.0)))
                .w(px(span.width as f32 * cell_width))
                .h(px(row_height))
                .rounded(px(2.))
                .bg(tone.opacity(0.26))
                .border_1()
                .border_color(tone.opacity(0.46))
                .test_support()
                .into_any_element()
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
struct TerminalCellStyle {
    foreground: Hsla,
    bold: bool,
    italic: bool,
    underline: bool,
}

fn terminal_cell_style(
    cell: &orbit_terminal::TerminalCell,
    palette: TerminalPalette,
) -> TerminalCellStyle {
    let inverse = cell.flags.contains(CellFlags::INVERSE);
    let mut foreground = if inverse {
        terminal_cell_background_color(cell.background, palette)
            .unwrap_or_else(|| theme::hex(palette.background))
    } else {
        terminal_color_with_palette(cell.foreground, palette)
    };
    if !inverse && cell.flags.contains(CellFlags::DIM) {
        foreground = foreground.opacity(0.7);
    }
    TerminalCellStyle {
        foreground,
        bold: cell
            .flags
            .intersects(CellFlags::BOLD | CellFlags::BOLD_ITALIC),
        italic: cell
            .flags
            .intersects(CellFlags::ITALIC | CellFlags::BOLD_ITALIC),
        underline: cell.flags.intersects(CellFlags::ALL_UNDERLINES),
    }
}

fn terminal_cell_background(
    cell: &orbit_terminal::TerminalCell,
    palette: TerminalPalette,
) -> Option<Hsla> {
    if cell.flags.contains(CellFlags::INVERSE) {
        Some(terminal_color_with_palette(cell.foreground, palette))
    } else {
        terminal_cell_background_color(cell.background, palette)
    }
}

fn terminal_cell_background_color(color: TerminalColor, palette: TerminalPalette) -> Option<Hsla> {
    match color {
        TerminalColor::Named(TerminalNamedColor::Background) => None,
        other => Some(terminal_color_with_palette(other, palette)),
    }
}

pub(super) fn normalized_cell_char(cell: &orbit_terminal::TerminalCell) -> char {
    if cell.character == '\0' {
        ' '
    } else {
        cell.character
    }
}

pub(super) fn mono_cell_width(family: &str, font_size: f32) -> f32 {
    let ratio = if family.contains("Menlo") || family.contains("DejaVu") {
        0.602
    } else if family.contains("Consolas") {
        0.55
    } else {
        0.60
    };
    font_size * ratio
}

fn terminal_color_with_palette(color: TerminalColor, palette: TerminalPalette) -> Hsla {
    match color {
        TerminalColor::Named(named) => match named {
            TerminalNamedColor::Black => theme::hex(palette.ansi[0]),
            TerminalNamedColor::Red => theme::hex(palette.ansi[1]),
            TerminalNamedColor::Green => theme::hex(palette.ansi[2]),
            TerminalNamedColor::Yellow => theme::hex(palette.ansi[3]),
            TerminalNamedColor::Blue => theme::hex(palette.ansi[4]),
            TerminalNamedColor::Magenta => theme::hex(palette.ansi[5]),
            TerminalNamedColor::Cyan => theme::hex(palette.ansi[6]),
            TerminalNamedColor::White => theme::hex(palette.ansi[7]),
            TerminalNamedColor::BrightBlack => theme::hex(palette.ansi[8]),
            TerminalNamedColor::BrightRed => theme::hex(palette.ansi[9]),
            TerminalNamedColor::BrightGreen => theme::hex(palette.ansi[10]),
            TerminalNamedColor::BrightYellow => theme::hex(palette.ansi[11]),
            TerminalNamedColor::BrightBlue => theme::hex(palette.ansi[12]),
            TerminalNamedColor::BrightMagenta => theme::hex(palette.ansi[13]),
            TerminalNamedColor::BrightCyan => theme::hex(palette.ansi[14]),
            TerminalNamedColor::BrightWhite => theme::hex(palette.ansi[15]),
            _ => theme::hex(palette.foreground),
        },
        TerminalColor::Spec(rgb) => theme::hex(
            (u32::from(rgb.r) << 24) | (u32::from(rgb.g) << 16) | (u32::from(rgb.b) << 8) | 0xFF,
        ),
        TerminalColor::Indexed(index) => indexed_color_with_palette(index, palette),
    }
}

fn indexed_color_with_palette(index: u8, palette: TerminalPalette) -> Hsla {
    match index {
        0..=15 => theme::hex(palette.ansi[usize::from(index)]),
        16..=231 => {
            let value = index - 16;
            let red = value / 36;
            let green = (value % 36) / 6;
            let blue = value % 6;
            let level = |channel: u8| {
                if channel == 0 { 0 } else { 55 + channel * 40 }
            };
            theme::hex(
                (u32::from(level(red)) << 24)
                    | (u32::from(level(green)) << 16)
                    | (u32::from(level(blue)) << 8)
                    | 0xFF,
            )
        }
        _ => {
            let gray = 8 + (index - 232) * 10;
            theme::hex(
                (u32::from(gray) << 24) | (u32::from(gray) << 16) | (u32::from(gray) << 8) | 0xFF,
            )
        }
    }
}

pub(super) fn offline_terminal_gate() -> AnyElement {
    div()
        .id("terminal-offline-gate")
        .size_full()
        .child(gate_panel_tinted(
            IconName::Lock,
            theme::danger(),
            "终端已锁定",
            "当前节点处于离线状态，无法建立远程会话。可返回机群总览恢复节点在线。",
        ))
        .test_support()
        .into_any_element()
}

fn terminal_pane_element_id(base: &str, pane_tab_id: Option<u64>) -> String {
    pane_tab_id.map_or_else(|| base.to_owned(), |tab_id| format!("{base}-{tab_id}"))
}

fn terminal_image_display_size(
    image: &orbit_terminal::TerminalImage,
    cell_width: f32,
    row_height: f32,
    available_width: f32,
    available_height: f32,
) -> Option<(f32, f32)> {
    if available_width <= 0. || available_height <= 0. {
        return None;
    }
    let aspect = if image.pixel_width > 0 && image.pixel_height > 0 {
        image.pixel_width as f32 / image.pixel_height as f32
    } else {
        1.
    };
    let mut width = image
        .display_width_px
        .map(|value| value as f32)
        .or_else(|| {
            image
                .display_columns
                .map(|columns| f32::from(columns) * cell_width)
        });
    let mut height = image
        .display_height_px
        .map(|value| value as f32)
        .or_else(|| image.display_rows.map(|rows| f32::from(rows) * row_height));
    match (width, height) {
        (Some(explicit_width), Some(explicit_height)) => {
            width = Some(explicit_width);
            height = Some(explicit_height);
        }
        (Some(explicit_width), None) => {
            width = Some(explicit_width);
            height = Some(explicit_width / aspect);
        }
        (None, Some(explicit_height)) => {
            width = Some(explicit_height * aspect);
            height = Some(explicit_height);
        }
        (None, None) => {
            width = Some(image.pixel_width.max(1) as f32);
            height = Some(image.pixel_height.max(1) as f32);
        }
    }
    let mut width = width?;
    let mut height = height?;
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return None;
    }
    let scale = (available_width / width)
        .min(available_height / height)
        .min(1.);
    if scale < 1. {
        width *= scale;
        height *= scale;
    }
    Some((width.max(2.), height.max(2.)))
}

fn terminal_bar_button(
    id: impl Into<String>,
    icon: IconName,
    active: bool,
    tone: Hsla,
) -> gpui::base::ObservedElement<Stateful<Div>> {
    div()
        .id(id.into())
        .size(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .when(active, |this| this.bg(tone.opacity(0.14)))
        .cursor_pointer()
        .hover(|style| style.bg(theme::tab_hover()))
        .child(theme::icon(icon, 13., tone))
        .test_support()
}

fn terminal_recording_name(name: &str) -> String {
    let mut output = String::new();
    for character in name.chars().take(48) {
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
            output.push(character);
        } else {
            output.push('_');
        }
    }
    let trimmed = output.trim_matches('_').trim_matches('.');
    if trimmed.is_empty() {
        "terminal".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn terminal_replay_path(raw: &str) -> std::path::PathBuf {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
    if trimmed == "~" {
        return std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(trimmed));
    }
    if let Some(relative) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return std::path::PathBuf::from(home).join(relative);
    }
    std::path::PathBuf::from(trimmed)
}

fn load_terminal_replay_file(
    raw_path: &str,
) -> Result<(std::path::PathBuf, AsciicastPlayer), String> {
    if raw_path.trim().is_empty() {
        return Err("请输入 asciicast v2 文件路径".to_owned());
    }
    let path = terminal_replay_path(raw_path);
    let metadata = std::fs::metadata(&path)
        .map_err(|error| format!("无法读取录制文件 {}：{error}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("录制路径不是文件：{}", path.display()));
    }
    if metadata.len() > 16 * 1024 * 1024 {
        return Err("asciicast 文件超过 16 MiB 上限".to_owned());
    }
    let content = std::fs::read_to_string(&path)
        .map_err(|error| format!("无法读取 asciicast 文件：{error}"))?;
    let recording = parse_asciicast(&content).map_err(|error| error.to_string())?;
    let player =
        AsciicastPlayer::new(recording).map_err(|error| format!("无法创建回放终端：{error}"))?;
    Ok((path, player))
}

const MAX_TERMINAL_TRIGGER_HISTORY: usize = 160;
const MAX_TERMINAL_TRIGGER_HISTORY_PER_SESSION: usize = 32;
const MAX_TERMINAL_TRIGGER_NOTIFICATIONS: usize = 24;
const MAX_TERMINAL_TRIGGER_PENDING_COMMANDS: usize = 8;
pub(super) const MAX_TERMINAL_TRIGGER_CONCURRENT_COMMANDS: usize = 4;
const TERMINAL_TRIGGER_NOTICE_INTERVAL_MS: u64 = 500;
const TERMINAL_TRIGGER_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const MAX_TERMINAL_TRIGGER_COMMAND_OUTPUT: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TerminalTriggerPumpOp {
    Pause(bool),
    Feed(String),
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalTriggerRecordKind {
    Notify,
    Bell,
    Highlight,
    SetTitle,
    SendText,
    LocalCommand,
}

impl TerminalTriggerRecordKind {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Notify => "通知",
            Self::Bell => "响铃",
            Self::Highlight => "高亮",
            Self::SetTitle => "标题",
            Self::SendText => "发送文本",
            Self::LocalCommand => "本地命令",
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct TerminalTriggerRecord {
    pub(super) id: u64,
    pub(super) kind: TerminalTriggerRecordKind,
    pub(super) session_id: String,
    pub(super) session_label: String,
    pub(super) rule_id: String,
    pub(super) rule_name: String,
    pub(super) summary: String,
    pub(super) detail: String,
    pub(super) color: Option<String>,
    pub(super) at_ms: u64,
}

#[derive(Debug, Clone)]
pub(super) struct TerminalTriggerNotice {
    pub(super) id: u64,
    pub(super) session_label: String,
    pub(super) rule_name: String,
    pub(super) title: String,
    pub(super) body: String,
    pub(super) at_ms: u64,
}

#[derive(Debug, Clone)]
pub(super) struct TerminalTriggerHighlight {
    pub(super) session_id: String,
    pub(super) label: Option<String>,
    pub(super) color: String,
    pub(super) line: String,
}

#[derive(Debug, Clone)]
pub(super) struct TerminalTriggerCommandRequest {
    pub(super) id: u64,
    pub(super) rule_id: String,
    pub(super) rule_name: String,
    pub(super) session_id: String,
    pub(super) session_label: String,
    pub(super) command: String,
    pub(super) redacted_command: String,
    pub(super) at_ms: u64,
}

pub(super) struct TerminalTriggerActiveCommand {
    pub(super) id: u64,
    pub(super) session_id: String,
    pub(super) rule_name: String,
    pub(super) redacted_command: String,
    pub(super) started_at_ms: u64,
    pub(super) cancel: Arc<AtomicBool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalTriggerActionKind {
    Notify,
    Bell,
    Highlight,
    SetTitle,
    SendText,
    RunLocalCommand,
}

impl TerminalTriggerActionKind {
    pub(super) const ALL: [Self; 6] = [
        Self::Notify,
        Self::Bell,
        Self::Highlight,
        Self::SetTitle,
        Self::SendText,
        Self::RunLocalCommand,
    ];

    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Notify => "notify",
            Self::Bell => "bell",
            Self::Highlight => "highlight",
            Self::SetTitle => "set-title",
            Self::SendText => "send-text",
            Self::RunLocalCommand => "run-local-command",
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Notify => "应用内通知",
            Self::Bell => "响铃提示",
            Self::Highlight => "高亮记录",
            Self::SetTitle => "临时标题",
            Self::SendText => "发送文本",
            Self::RunLocalCommand => "本地命令",
        }
    }
}

pub(super) struct TerminalTriggerDialog {
    pub(super) draft_rules: Vec<OutputTriggerRule>,
    pub(super) editing: Option<usize>,
    pub(super) action_kind: TerminalTriggerActionKind,
    pub(super) case_insensitive: bool,
    pub(super) once: bool,
    pub(super) error: Option<String>,
    pub(super) notice: Option<String>,
    pub(super) name_input: Entity<InputState>,
    pub(super) pattern_input: Entity<InputState>,
    pub(super) hosts_input: Entity<InputState>,
    pub(super) groups_input: Entity<InputState>,
    pub(super) delay_input: Entity<InputState>,
    pub(super) cooldown_input: Entity<InputState>,
    pub(super) notify_title_input: Entity<InputState>,
    pub(super) notify_body_input: Entity<InputState>,
    pub(super) highlight_color_input: Entity<InputState>,
    pub(super) highlight_label_input: Entity<InputState>,
    pub(super) set_title_input: Entity<InputState>,
    pub(super) send_text_input: Entity<InputState>,
    pub(super) command_input: Entity<InputState>,
    pub(super) json_input: Entity<TextareaState>,
}

pub(super) struct TerminalTriggerWorkbench {
    pub(super) rules: Vec<OutputTriggerRule>,
    pub(super) engine: OutputTriggerEngine,
    pub(super) history: VecDeque<TerminalTriggerRecord>,
    pub(super) notifications: VecDeque<TerminalTriggerNotice>,
    pub(super) latest_notification: Option<TerminalTriggerNotice>,
    pub(super) latest_highlight: Option<TerminalTriggerHighlight>,
    pub(super) transient_titles: HashMap<String, String>,
    pub(super) dialog: Option<TerminalTriggerDialog>,
    pub(super) pending_commands: VecDeque<TerminalTriggerCommandRequest>,
    pub(super) active_commands: Vec<TerminalTriggerActiveCommand>,
    pub(super) command_error: Option<String>,
    pub(super) next_event_id: u64,
    pub(super) next_command_id: u64,
    notify_last_ms: HashMap<String, u64>,
    pub(super) load_error: Option<String>,
}

impl TerminalTriggerWorkbench {
    pub(super) fn empty(preview: bool) -> Self {
        let rules = if preview {
            demo_terminal_trigger_rules()
        } else {
            Vec::new()
        };
        let engine = OutputTriggerEngine::new(rules.clone()).unwrap_or_default();
        Self {
            rules,
            engine,
            history: VecDeque::new(),
            notifications: VecDeque::new(),
            latest_notification: None,
            latest_highlight: None,
            transient_titles: HashMap::new(),
            dialog: None,
            pending_commands: VecDeque::new(),
            active_commands: Vec::new(),
            command_error: None,
            next_event_id: 1,
            next_command_id: 1,
            notify_last_ms: HashMap::new(),
            load_error: None,
        }
    }

    pub(super) fn preview() -> Self {
        Self::empty(true)
    }

    pub(super) fn from_runtime(runtime: &NativeRuntime) -> Self {
        let mut workbench = Self::empty(false);
        workbench.reload_from_runtime(runtime);
        workbench
    }

    pub(super) fn reload_from_runtime(&mut self, runtime: &NativeRuntime) {
        self.dialog = None;
        self.pending_commands.clear();
        self.command_error = None;
        match runtime.load_terminal_triggers_blocking() {
            Ok(rules) => match OutputTriggerEngine::new(rules.clone()) {
                Ok(engine) => {
                    self.rules = rules;
                    self.engine = engine;
                    self.load_error = None;
                }
                Err(error) => {
                    self.rules.clear();
                    self.engine = OutputTriggerEngine::default();
                    self.load_error = Some(format!("触发器配置无效: {error}"));
                }
            },
            Err(error) => {
                self.rules.clear();
                self.engine = OutputTriggerEngine::default();
                self.load_error = Some(format!("读取触发器失败 ({}): {error}", error.code()));
            }
        }
    }

    pub(super) fn apply_rules(&mut self, rules: Vec<OutputTriggerRule>) -> Result<(), String> {
        validate_trigger_rules(&rules).map_err(|error| error.to_string())?;
        if rules.len() > MAX_RUNTIME_TRIGGER_RULES {
            return Err(format!("最多允许 {MAX_RUNTIME_TRIGGER_RULES} 条触发器规则"));
        }
        self.engine
            .set_rules(rules.clone())
            .map_err(|error| error.to_string())?;
        self.rules = rules;
        self.load_error = None;
        Ok(())
    }

    pub(super) fn transient_title(&self, session_id: &str) -> Option<&str> {
        self.transient_titles.get(session_id).map(String::as_str)
    }

    pub(super) fn clear_transient_title(&mut self, session_id: &str) {
        self.transient_titles.remove(session_id);
    }

    pub(super) fn pending_command(&self) -> Option<&TerminalTriggerCommandRequest> {
        self.pending_commands.front()
    }

    pub(super) fn close_session(&mut self, session_id: &str) {
        self.engine.close_session(session_id);
        self.transient_titles.remove(session_id);
        self.pending_commands
            .retain(|request| request.session_id != session_id);
        for active in &self.active_commands {
            if active.session_id == session_id {
                active.cancel.store(true, Ordering::SeqCst);
            }
        }
        if self
            .latest_highlight
            .as_ref()
            .is_some_and(|highlight| highlight.session_id == session_id)
        {
            self.latest_highlight = None;
        }
    }

    pub(super) fn shutdown(&mut self) {
        self.engine.shutdown();
        for active in &self.active_commands {
            active.cancel.store(true, Ordering::SeqCst);
        }
        self.active_commands.clear();
        self.pending_commands.clear();
        self.dialog = None;
        self.command_error = None;
        self.transient_titles.clear();
        self.history.clear();
        self.notifications.clear();
        self.latest_notification = None;
        self.latest_highlight = None;
        self.notify_last_ms.clear();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record(
        &mut self,
        kind: TerminalTriggerRecordKind,
        event: &OutputTriggerEvent,
        session_label: &str,
        rule_id: &str,
        rule_name: &str,
        summary: String,
        detail: String,
        color: Option<String>,
        at_ms: u64,
    ) -> u64 {
        let id = self.next_event_id;
        self.next_event_id = self.next_event_id.wrapping_add(1).max(1);
        let record = TerminalTriggerRecord {
            id,
            kind,
            session_id: event.session_id.clone(),
            session_label: session_label.to_owned(),
            rule_id: rule_id.to_owned(),
            rule_name: rule_name.to_owned(),
            summary,
            detail,
            color,
            at_ms,
        };
        let mut session_count = self
            .history
            .iter()
            .filter(|entry| entry.session_id == record.session_id)
            .count();
        while session_count >= MAX_TERMINAL_TRIGGER_HISTORY_PER_SESSION {
            let Some(index) = self
                .history
                .iter()
                .position(|entry| entry.session_id == record.session_id)
            else {
                break;
            };
            self.history.remove(index);
            session_count -= 1;
        }
        while self.history.len() >= MAX_TERMINAL_TRIGGER_HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(record);
        id
    }

    fn should_emit_notification(&mut self, session_id: &str, rule_id: &str, now_ms: u64) -> bool {
        let key = format!("{session_id}\0{rule_id}");
        if let Some(last) = self.notify_last_ms.get(&key)
            && now_ms < last.saturating_add(TERMINAL_TRIGGER_NOTICE_INTERVAL_MS)
        {
            return false;
        }
        self.notify_last_ms.insert(key, now_ms);
        if self.notify_last_ms.len() > MAX_TERMINAL_TRIGGER_HISTORY
            && let Some(oldest) = self
                .notify_last_ms
                .iter()
                .min_by_key(|(_, timestamp)| **timestamp)
                .map(|(key, _)| key.clone())
        {
            self.notify_last_ms.remove(&oldest);
        }
        true
    }

    fn push_notification(&mut self, notice: TerminalTriggerNotice) {
        self.latest_notification = Some(notice.clone());
        while self.notifications.len() >= MAX_TERMINAL_TRIGGER_NOTIFICATIONS {
            self.notifications.pop_front();
        }
        self.notifications.push_back(notice);
    }
}

impl Drop for OrbitShell {
    fn drop(&mut self) {
        self.cleanup_terminal_triggers();
    }
}

impl OrbitShell {
    pub(super) fn feed_terminal_trigger_output(
        &mut self,
        session_id: &str,
        host: Option<&str>,
        group: Option<&str>,
        output: &str,
        now_ms: u64,
    ) -> bool {
        let context = OutputTriggerContext::new(session_id, host, group, now_ms);
        let events = self.terminal_triggers.engine.feed(&context, output);
        let mut changed = false;
        for event in events {
            changed |= self.dispatch_terminal_trigger_event(event, now_ms);
        }
        changed
    }

    pub(super) fn poll_terminal_triggers(&mut self, now_ms: u64, cx: &mut Context<Self>) -> bool {
        let events = self.terminal_triggers.engine.poll_due(now_ms);
        let mut changed = false;
        for event in events {
            changed |= self.dispatch_terminal_trigger_event(event, now_ms);
        }
        if changed {
            cx.notify();
        }
        changed
    }

    pub(super) fn dispatch_terminal_trigger_event(
        &mut self,
        event: OutputTriggerEvent,
        now_ms: u64,
    ) -> bool {
        let rule_name = self
            .terminal_triggers
            .rules
            .iter()
            .find(|rule| rule.id == event.rule_id)
            .map(|rule| rule.name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| event.rule_id.clone());
        let session_label = self
            .terminal_tabs
            .iter()
            .find(|tab| tab.dom_key() == event.session_id)
            .map(|tab| {
                self.terminal_triggers
                    .transient_title(&event.session_id)
                    .unwrap_or(&tab.node_name)
                    .to_owned()
            })
            .unwrap_or_else(|| event.session_id.clone());
        let rule_id = event.rule_id.clone();
        match &event.action {
            OutputTriggerAction::Notify { title, body } => {
                let allowed = self.terminal_triggers.should_emit_notification(
                    &event.session_id,
                    &rule_id,
                    now_ms,
                );
                let summary = if allowed {
                    format!("应用内通知 · {}", trigger_line_excerpt(title, 96))
                } else {
                    "应用内通知已限流".to_owned()
                };
                let detail = trigger_line_excerpt(body, 280);
                let id = self.terminal_triggers.record(
                    TerminalTriggerRecordKind::Notify,
                    &event,
                    &session_label,
                    &rule_id,
                    &rule_name,
                    summary,
                    detail.clone(),
                    None,
                    now_ms,
                );
                if allowed {
                    let notice = TerminalTriggerNotice {
                        id,
                        session_label: session_label.clone(),
                        rule_name: rule_name.clone(),
                        title: title.clone(),
                        body: body.clone(),
                        at_ms: now_ms,
                    };
                    self.terminal_triggers.push_notification(notice);
                    self.model.activity = format!(
                        "触发器通知 · {rule_name} · {} — {}",
                        trigger_line_excerpt(title, 64),
                        trigger_line_excerpt(body, 120)
                    );
                }
                true
            }
            OutputTriggerAction::Bell => self.emit_terminal_trigger_bell(
                &event.session_id,
                &session_label,
                &rule_name,
                now_ms,
            ),
            OutputTriggerAction::Highlight { color, label, .. } => {
                let label_text = label
                    .clone()
                    .filter(|label| !label.trim().is_empty())
                    .unwrap_or_else(|| "匹配高亮".to_owned());
                let excerpt = trigger_line_excerpt(&event.line, 280);
                self.terminal_triggers.latest_highlight = Some(TerminalTriggerHighlight {
                    session_id: event.session_id.clone(),
                    label: label.clone(),
                    color: color.clone(),
                    line: event.line.clone(),
                });
                self.terminal_triggers.record(
                    TerminalTriggerRecordKind::Highlight,
                    &event,
                    &session_label,
                    &rule_id,
                    &rule_name,
                    format!("高亮 · {label_text}"),
                    excerpt.clone(),
                    Some(color.clone()),
                    now_ms,
                );
                self.model.activity = format!(
                    "触发器高亮 · {rule_name} · {label_text} · {}",
                    trigger_line_excerpt(&excerpt, 120)
                );
                true
            }
            OutputTriggerAction::SetTitle { title } => {
                let title = title.trim().to_owned();
                if title.is_empty() {
                    self.terminal_triggers
                        .clear_transient_title(&event.session_id);
                } else {
                    self.terminal_triggers
                        .transient_titles
                        .insert(event.session_id.clone(), title.clone());
                }
                self.terminal_triggers.record(
                    TerminalTriggerRecordKind::SetTitle,
                    &event,
                    &session_label,
                    &rule_id,
                    &rule_name,
                    if title.is_empty() {
                        "已重置临时标题".to_owned()
                    } else {
                        format!("临时标题 · {title}")
                    },
                    event.line.chars().take(280).collect(),
                    None,
                    now_ms,
                );
                self.model.activity = if title.is_empty() {
                    format!("触发器已重置 {session_label} 的临时标题")
                } else {
                    format!("触发器临时标题 · {title}")
                };
                true
            }
            OutputTriggerAction::SendText { text } => {
                let bytes = encode_trigger_send_text(text);
                let sent = !bytes.is_empty()
                    && self
                        .terminal_tabs
                        .iter()
                        .find_map(|tab| {
                            (tab.dom_key() == event.session_id
                                && matches!(tab.status, TerminalStatus::Connected))
                            .then(|| match tab.kind {
                                TerminalKind::Ssh => tab.session.as_ref().is_some_and(|session| {
                                    !session.is_closed() && session.send_input(bytes.clone())
                                }),
                                TerminalKind::Telnet => false,
                                TerminalKind::Local => {
                                    tab.local_session.as_ref().is_some_and(|session| {
                                        !session.is_closed() && session.send_input(bytes.clone())
                                    })
                                }
                            })
                        })
                        .unwrap_or(false);
                let summary = if sent {
                    format!("已向会话发送 {} 字节", bytes.len())
                } else {
                    "会话已关闭，发送文本已丢弃".to_owned()
                };
                self.terminal_triggers.record(
                    TerminalTriggerRecordKind::SendText,
                    &event,
                    &session_label,
                    &rule_id,
                    &rule_name,
                    summary.clone(),
                    String::new(),
                    None,
                    now_ms,
                );
                self.model.activity = format!("触发器 · {rule_name} · {summary}");
                true
            }
            OutputTriggerAction::RunLocalCommand { command } => {
                let redacted = redact_trigger_command(command);
                if self.terminal_triggers.pending_commands.len()
                    >= MAX_TERMINAL_TRIGGER_PENDING_COMMANDS
                {
                    self.terminal_triggers.record(
                        TerminalTriggerRecordKind::LocalCommand,
                        &event,
                        &session_label,
                        &rule_id,
                        &rule_name,
                        "本地命令确认队列已满，未加入".to_owned(),
                        redacted.clone(),
                        None,
                        now_ms,
                    );
                    self.model.activity = "触发器本地命令确认队列已满，已忽略".to_owned();
                    return true;
                }
                let request_id = self.terminal_triggers.next_command_id;
                self.terminal_triggers.next_command_id = self
                    .terminal_triggers
                    .next_command_id
                    .wrapping_add(1)
                    .max(1);
                self.terminal_triggers
                    .pending_commands
                    .push_back(TerminalTriggerCommandRequest {
                        id: request_id,
                        rule_id: rule_id.clone(),
                        rule_name: rule_name.clone(),
                        session_id: event.session_id.clone(),
                        session_label: session_label.clone(),
                        command: command.clone(),
                        redacted_command: redacted.clone(),
                        at_ms: now_ms,
                    });
                self.terminal_triggers.command_error = None;
                self.terminal_triggers.record(
                    TerminalTriggerRecordKind::LocalCommand,
                    &event,
                    &session_label,
                    &rule_id,
                    &rule_name,
                    "等待确认执行本地命令".to_owned(),
                    redacted.clone(),
                    None,
                    now_ms,
                );
                self.model.activity = format!("触发器请求确认本地命令 · {redacted}");
                true
            }
        }
    }

    pub(super) fn emit_terminal_trigger_bell(
        &mut self,
        session_id: &str,
        session_label: &str,
        rule_name: &str,
        now_ms: u64,
    ) -> bool {
        let event = OutputTriggerEvent {
            rule_id: "terminal-bell".to_owned(),
            session_id: session_id.to_owned(),
            action: OutputTriggerAction::Bell,
            line: String::new(),
            matched_text: String::new(),
            match_span: orbit_terminal::OutputTriggerSpan { start: 0, end: 0 },
            capture_spans: Vec::new(),
            highlight_span: None,
            line_truncated: false,
            matched_truncated: false,
            triggered_at_ms: now_ms,
            due_at_ms: now_ms,
            delayed: false,
        };
        self.terminal_triggers.record(
            TerminalTriggerRecordKind::Bell,
            &event,
            session_label,
            "terminal-bell",
            rule_name,
            format!("终端响铃 · {rule_name}"),
            format!("{session_label} 状态栏响铃提示（未调用系统音频 API）"),
            None,
            now_ms,
        );
        self.model.activity = format!("终端响铃 · {session_label} · {rule_name}");
        true
    }

    pub(super) fn reset_terminal_trigger_title(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(session_id) = self
            .terminal_tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(LiveTerminal::dom_key)
        else {
            return;
        };
        if self
            .terminal_triggers
            .transient_titles
            .remove(&session_id)
            .is_some()
        {
            self.model.activity = "已恢复终端标签的原始标题".to_owned();
            cx.notify();
        }
    }

    pub(super) fn cancel_terminal_trigger_command(
        &mut self,
        request_id: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .terminal_triggers
            .pending_commands
            .iter()
            .position(|request| request.id == request_id)
        else {
            return;
        };
        let Some(request) = self.terminal_triggers.pending_commands.remove(index) else {
            return;
        };
        self.terminal_triggers.command_error = None;
        self.record_local_command_status(&request, "已取消，未执行本地命令", cx);
    }

    pub(super) fn confirm_terminal_trigger_command(
        &mut self,
        request_id: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .terminal_triggers
            .pending_commands
            .iter()
            .position(|request| request.id == request_id)
        else {
            return;
        };
        if !self.is_runtime_open() {
            let Some(request) = self.terminal_triggers.pending_commands.remove(index) else {
                return;
            };
            self.terminal_triggers.command_error = None;
            self.record_local_command_status(
                &request,
                "预览模式：本地命令未执行，未写入数据库",
                cx,
            );
            return;
        }
        if self.terminal_triggers.active_commands.len() >= MAX_TERMINAL_TRIGGER_CONCURRENT_COMMANDS
        {
            self.terminal_triggers.command_error = Some(format!(
                "每个窗口最多同时运行 {} 条触发器本地命令，请等待或取消正在运行的命令",
                MAX_TERMINAL_TRIGGER_CONCURRENT_COMMANDS
            ));
            cx.notify();
            return;
        }
        let Some(request) = self.terminal_triggers.pending_commands.remove(index) else {
            return;
        };
        self.terminal_triggers.command_error = None;
        let execution_id = self.terminal_triggers.next_command_id;
        self.terminal_triggers.next_command_id = self
            .terminal_triggers
            .next_command_id
            .wrapping_add(1)
            .max(1);
        let cancel = Arc::new(AtomicBool::new(false));
        self.terminal_triggers
            .active_commands
            .push(TerminalTriggerActiveCommand {
                id: execution_id,
                session_id: request.session_id.clone(),
                rule_name: request.rule_name.clone(),
                redacted_command: request.redacted_command.clone(),
                started_at_ms: terminal_trigger_now_ms(),
                cancel: Arc::clone(&cancel),
            });
        self.model.activity = format!("已确认执行触发器本地命令 · {}", request.redacted_command);
        let command = request.command.clone();
        let task = cx.background_executor().spawn(async move {
            execute_trigger_command(
                &command,
                TERMINAL_TRIGGER_COMMAND_TIMEOUT,
                &cancel,
                MAX_TERMINAL_TRIGGER_COMMAND_OUTPUT,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_terminal_trigger_command(execution_id, request, result, cx);
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn cancel_active_terminal_trigger_command(
        &mut self,
        execution_id: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self
            .terminal_triggers
            .active_commands
            .iter()
            .find(|active| active.id == execution_id)
        else {
            return;
        };
        if !active.cancel.swap(true, Ordering::SeqCst) {
            let name = active.rule_name.clone();
            self.model.activity = format!("正在取消触发器本地命令 · {name}");
            cx.notify();
        }
    }

    fn finish_terminal_trigger_command(
        &mut self,
        execution_id: u64,
        request: TerminalTriggerCommandRequest,
        result: TerminalTriggerCommandResult,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .terminal_triggers
            .active_commands
            .iter()
            .position(|active| active.id == execution_id)
        else {
            return;
        };
        self.terminal_triggers.active_commands.remove(index);
        let detail = match result.outcome {
            TerminalTriggerCommandOutcome::Completed { code } => {
                let mut detail = code.map_or_else(
                    || "本地命令已结束（无退出码）".to_owned(),
                    |code| format!("本地命令完成 · exit {code}"),
                );
                if result.output_truncated {
                    detail.push_str(&format!(
                        " · 输出超过 {} KB，已截断且未记录输出",
                        MAX_TERMINAL_TRIGGER_COMMAND_OUTPUT / 1024
                    ));
                } else {
                    detail.push_str(" · 输出未写入历史");
                }
                detail
            }
            TerminalTriggerCommandOutcome::TimedOut => "本地命令超时，进程已终止".to_owned(),
            TerminalTriggerCommandOutcome::Cancelled => "本地命令已取消".to_owned(),
            TerminalTriggerCommandOutcome::Failed => "无法启动本地命令".to_owned(),
        };
        let event = OutputTriggerEvent {
            rule_id: request.rule_id.clone(),
            session_id: request.session_id.clone(),
            action: OutputTriggerAction::RunLocalCommand {
                command: request.redacted_command.clone(),
            },
            line: String::new(),
            matched_text: String::new(),
            match_span: orbit_terminal::OutputTriggerSpan { start: 0, end: 0 },
            capture_spans: Vec::new(),
            highlight_span: None,
            line_truncated: false,
            matched_truncated: false,
            triggered_at_ms: request.at_ms,
            due_at_ms: request.at_ms,
            delayed: false,
        };
        self.terminal_triggers.record(
            TerminalTriggerRecordKind::LocalCommand,
            &event,
            &request.session_label,
            &request.rule_id,
            &request.rule_name,
            detail.clone(),
            request.redacted_command.clone(),
            None,
            terminal_trigger_now_ms(),
        );
        self.model.activity = format!("触发器本地命令 · {} · {detail}", request.rule_name);
        cx.notify();
    }

    fn record_local_command_status(
        &mut self,
        request: &TerminalTriggerCommandRequest,
        message: &str,
        cx: &mut Context<Self>,
    ) {
        let event = OutputTriggerEvent {
            rule_id: request.rule_id.clone(),
            session_id: request.session_id.clone(),
            action: OutputTriggerAction::RunLocalCommand {
                command: request.redacted_command.clone(),
            },
            line: String::new(),
            matched_text: String::new(),
            match_span: orbit_terminal::OutputTriggerSpan { start: 0, end: 0 },
            capture_spans: Vec::new(),
            highlight_span: None,
            line_truncated: false,
            matched_truncated: false,
            triggered_at_ms: request.at_ms,
            due_at_ms: request.at_ms,
            delayed: false,
        };
        self.terminal_triggers.record(
            TerminalTriggerRecordKind::LocalCommand,
            &event,
            &request.session_label,
            &request.rule_id,
            &request.rule_name,
            message.to_owned(),
            request.redacted_command.clone(),
            None,
            terminal_trigger_now_ms(),
        );
        self.model.activity = format!("{} · {}", request.rule_name, message);
        cx.notify();
    }

    pub(super) fn cleanup_terminal_triggers(&mut self) {
        self.terminal_triggers.shutdown();
    }
}

pub(super) fn encode_trigger_send_text(text: &str) -> Vec<u8> {
    let mut output = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                output.push(b'\r');
            }
            '\n' => output.push(b'\r'),
            '\t' => output.push(b'\t'),
            character if character.is_control() => {}
            character => {
                let mut bytes = [0u8; 4];
                let encoded = character.encode_utf8(&mut bytes).as_bytes();
                if output.len().saturating_add(encoded.len()) > MAX_TERMINAL_TRIGGER_COMMAND_OUTPUT
                {
                    break;
                }
                output.extend_from_slice(encoded);
            }
        }
        if output.len() > MAX_TERMINAL_TRIGGER_COMMAND_OUTPUT {
            output.truncate(MAX_TERMINAL_TRIGGER_COMMAND_OUTPUT);
            break;
        }
    }
    output
}

pub(super) fn redact_trigger_command(command: &str) -> String {
    let mut tokens = command.split_whitespace().peekable();
    let mut redacted = Vec::new();
    let mut redact_next = false;
    while let Some(token) = tokens.next() {
        if redact_next {
            let lower = token.to_ascii_lowercase();
            let scheme = matches!(
                lower.trim_matches(['\'', '"']),
                "bearer" | "basic" | "digest"
            );
            redacted.push("[REDACTED]".to_owned());
            redact_next = scheme;
            continue;
        }
        let lower = token.to_ascii_lowercase();
        if lower.contains("authorization:") && lower.trim_end_matches(['\'', '"']).ends_with(':') {
            redacted.push(redact_token_value(token).1);
            redact_next = true;
            continue;
        }
        if lower.starts_with('-')
            && !lower.contains('=')
            && token_sensitive_key(&lower)
            && tokens.peek().is_some()
        {
            redacted.push(token.to_owned());
            redact_next = true;
            continue;
        }
        let (is_sensitive, value) = redact_token_value(token);
        redacted.push(if is_sensitive {
            value
        } else {
            token.to_owned()
        });
    }
    if redacted.is_empty() && !command.trim().is_empty() {
        return "[REDACTED]".to_owned();
    }
    redacted.join(" ")
}

fn token_sensitive_key(lower: &str) -> bool {
    let key = lower.trim_start_matches('-');
    matches!(
        key,
        "p" | "password"
            | "pass"
            | "passwd"
            | "passphrase"
            | "token"
            | "access-token"
            | "auth"
            | "authorization"
            | "secret"
            | "api-key"
            | "apikey"
            | "credential"
            | "credentials"
    )
}

fn redact_token_value(token: &str) -> (bool, String) {
    let lower = token.to_ascii_lowercase();
    let Some(index) = lower.find('=').or_else(|| {
        lower
            .find("authorization:")
            .map(|index| index + "authorization:".len())
    }) else {
        if lower.contains("bearer") || lower.contains("basic") {
            return (true, "[REDACTED]".to_owned());
        }
        return (false, token.to_owned());
    };
    let key = lower[..index].trim_matches(|character| {
        character == '-' || character == '\'' || character == '"' || character == ':'
    });
    let sensitive = key.starts_with("--")
        || key.contains("password")
        || key.contains("passwd")
        || key.contains("passphrase")
        || key.contains("token")
        || key.contains("secret")
        || key.contains("api_key")
        || key.contains("api-key")
        || key.contains("apikey")
        || key.contains("authorization")
        || key.contains("credential");
    if sensitive {
        let mut value = token[..index].to_owned();
        value.push_str("[REDACTED]");
        (true, value)
    } else {
        (false, token.to_owned())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalTriggerCommandOutcome {
    Completed { code: Option<i32> },
    TimedOut,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TerminalTriggerCommandResult {
    pub(super) outcome: TerminalTriggerCommandOutcome,
    pub(super) output_bytes: usize,
    pub(super) output_truncated: bool,
}

#[derive(Default)]
struct CapturedTriggerOutput {
    bytes: Vec<u8>,
    truncated: bool,
    readers_done: usize,
}

pub(super) fn execute_trigger_command(
    command: &str,
    timeout: Duration,
    cancel: &AtomicBool,
    max_output: usize,
) -> TerminalTriggerCommandResult {
    if command.trim().is_empty() {
        return TerminalTriggerCommandResult {
            outcome: TerminalTriggerCommandOutcome::Failed,
            output_bytes: 0,
            output_truncated: false,
        };
    }
    let mut process = trigger_shell_command(command);
    configure_trigger_command_environment(&mut process);
    process
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match process.spawn() {
        Ok(child) => child,
        Err(_) => {
            return TerminalTriggerCommandResult {
                outcome: TerminalTriggerCommandOutcome::Failed,
                output_bytes: 0,
                output_truncated: false,
            };
        }
    };
    let captured = Arc::new(Mutex::new(CapturedTriggerOutput::default()));
    if let Some(stdout) = child.stdout.take() {
        spawn_trigger_output_reader(stdout, Arc::clone(&captured), max_output);
    } else {
        if let Ok(mut output) = captured.lock() {
            output.readers_done += 1;
        }
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_trigger_output_reader(stderr, Arc::clone(&captured), max_output);
    } else if let Ok(mut output) = captured.lock() {
        output.readers_done += 1;
    }
    let deadline = Instant::now() + timeout;
    let outcome = loop {
        if cancel.load(Ordering::SeqCst) {
            terminate_trigger_child(&mut child);
            break TerminalTriggerCommandOutcome::Cancelled;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let code = status.code();
                break TerminalTriggerCommandOutcome::Completed { code };
            }
            Ok(None) => {}
            Err(_) => {
                terminate_trigger_child(&mut child);
                break TerminalTriggerCommandOutcome::Failed;
            }
        }
        if Instant::now() >= deadline {
            terminate_trigger_child(&mut child);
            break TerminalTriggerCommandOutcome::TimedOut;
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    if matches!(outcome, TerminalTriggerCommandOutcome::Completed { .. }) {
        let wait_until = Instant::now() + Duration::from_millis(200);
        while Instant::now() < wait_until {
            let done = captured
                .lock()
                .map(|output| output.readers_done >= 2)
                .unwrap_or(true);
            if done {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let (output_bytes, output_truncated) = captured
        .lock()
        .map(|output| (output.bytes.len(), output.truncated))
        .unwrap_or((0, false));
    TerminalTriggerCommandResult {
        outcome,
        output_bytes,
        output_truncated,
    }
}

fn trigger_shell_command(command: &str) -> Command {
    #[cfg(windows)]
    {
        let mut process = Command::new("cmd");
        process.args(["/C", command]);
        process
    }
    #[cfg(not(windows))]
    {
        let mut process = Command::new("/bin/sh");
        process.args(["-c", command]);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            process.process_group(0);
        }
        process
    }
}

fn configure_trigger_command_environment(command: &mut Command) {
    command.env_clear();
    const SAFE_ENV: &[&str] = &[
        "PATH",
        "HOME",
        "USER",
        "LOGNAME",
        "TMPDIR",
        "TMP",
        "TEMP",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "USERPROFILE",
        "PATHEXT",
    ];
    for key in SAFE_ENV {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    #[cfg(not(windows))]
    if std::env::var_os("PATH").is_none() {
        command.env("PATH", "/usr/local/bin:/usr/bin:/bin");
    }
}

fn spawn_trigger_output_reader<R: std::io::Read + Send + 'static>(
    mut reader: R,
    captured: Arc<Mutex<CapturedTriggerOutput>>,
    max_output: usize,
) {
    std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    if let Ok(mut output) = captured.lock() {
                        let remaining = max_output.saturating_sub(output.bytes.len());
                        let keep = remaining.min(read);
                        output.bytes.extend_from_slice(&buffer[..keep]);
                        if keep < read {
                            output.truncated = true;
                        }
                    }
                }
            }
        }
        if let Ok(mut output) = captured.lock() {
            output.readers_done += 1;
        }
    });
}

fn terminate_trigger_child(child: &mut Child) {
    let pid = child.id();
    let _ = child.kill();
    #[cfg(unix)]
    {
        let _ = Command::new("/bin/kill")
            .args(["-KILL", &format!("-{pid}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.wait();
}

fn demo_terminal_trigger_rules() -> Vec<OutputTriggerRule> {
    vec![
        OutputTriggerRule {
            id: "demo-error".to_owned(),
            name: "演示 · 错误通知".to_owned(),
            enabled: true,
            pattern: r"(?i)error|failed|exception".to_owned(),
            case_insensitive: false,
            actions: vec![OutputTriggerAction::Notify {
                title: "检测到错误".to_owned(),
                body: "$0".to_owned(),
            }],
            scope: OutputTriggerScope::default(),
            once: false,
            delay_ms: 0,
            cooldown_ms: 1_000,
        },
        OutputTriggerRule {
            id: "demo-warning".to_owned(),
            name: "演示 · 警告高亮".to_owned(),
            enabled: true,
            pattern: r"(?i)warning|deprecated".to_owned(),
            case_insensitive: false,
            actions: vec![OutputTriggerAction::Highlight {
                range: orbit_terminal::OutputTriggerRange::Match,
                color: "yellow".to_owned(),
                label: Some("警告".to_owned()),
            }],
            scope: OutputTriggerScope::default(),
            once: false,
            delay_ms: 0,
            cooldown_ms: 0,
        },
    ]
}

fn terminal_trigger_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn trigger_line_excerpt(line: &str, max_chars: usize) -> String {
    let trimmed = line.trim();
    let mut output = trimmed.chars().take(max_chars).collect::<String>();
    if trimmed.chars().count() > max_chars {
        output.push('…');
    }
    output
}

fn trigger_highlight_color(color: &str) -> Hsla {
    match color.trim().to_ascii_lowercase().as_str() {
        "red" | "danger" | "crimson" => theme::danger(),
        "yellow" | "amber" | "gold" => theme::warning(),
        "green" | "success" => theme::success(),
        "blue" | "cyan" => theme::accent(),
        "purple" | "magenta" | "violet" => theme::hex(0xC39BFFFF),
        "orange" => theme::hex(0xFFAD66FF),
        _ => theme::accent_bright(),
    }
}

impl OrbitShell {
    pub(super) fn open_terminal_triggers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal_triggers.dialog.is_some() {
            cx.notify();
            return;
        }
        if !self.is_runtime_open() && self.terminal_triggers.rules.is_empty() {
            self.terminal_triggers.rules = demo_terminal_trigger_rules();
            if let Ok(engine) = OutputTriggerEngine::new(self.terminal_triggers.rules.clone()) {
                self.terminal_triggers.engine = engine;
            }
        }
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("规则名称"));
        let pattern_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("正则表达式，例如 ERROR: (.*)"));
        let hosts_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Host 作用域，逗号分隔；留空任意"));
        let groups_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("分组作用域，逗号分隔；留空任意"));
        let delay_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("延迟毫秒，0–86400000"));
        let cooldown_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("冷却毫秒，0–86400000"));
        let notify_title_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("通知标题，可含 $1"));
        let notify_body_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("通知正文，可含 $0 / ${1}"));
        let highlight_color_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("颜色，例如 yellow"));
        let highlight_label_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("可选标签，例如 警告"));
        let set_title_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("临时标题，可含捕获变量"));
        let send_text_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("发送到匹配会话的文本（不会进入命令记录）")
        });
        let command_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("本地命令（执行前必须二次确认）"));
        let json_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("在此粘贴导入 JSON，或点击「导出」生成规则 JSON")
                .rows(7)
        });
        delay_input.update(cx, |state, cx| {
            state.set_value("0", window, cx);
        });
        cooldown_input.update(cx, |state, cx| {
            state.set_value("0", window, cx);
        });
        highlight_color_input.update(cx, |state, cx| {
            state.set_value("yellow", window, cx);
        });
        notify_title_input.update(cx, |state, cx| {
            state.set_value("", window, cx);
        });
        set_title_input.update(cx, |state, cx| {
            state.set_value("", window, cx);
        });
        let draft_rules = self.terminal_triggers.rules.clone();
        let load_error = self.terminal_triggers.load_error.clone();
        self.terminal_triggers.dialog = Some(TerminalTriggerDialog {
            draft_rules,
            editing: None,
            action_kind: TerminalTriggerActionKind::Notify,
            case_insensitive: false,
            once: false,
            error: load_error,
            notice: None,
            name_input,
            pattern_input,
            hosts_input,
            groups_input,
            delay_input,
            cooldown_input,
            notify_title_input,
            notify_body_input,
            highlight_color_input,
            highlight_label_input,
            set_title_input,
            send_text_input,
            command_input,
            json_input,
        });
        self.settings_open = false;
        self.local_terminal_dialog = None;
        cx.notify();
    }

    pub(super) fn close_terminal_triggers_dialog(&mut self, cx: &mut Context<Self>) {
        self.terminal_triggers.dialog = None;
        cx.notify();
    }

    fn reset_terminal_trigger_form(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
            dialog.editing = None;
            dialog.action_kind = TerminalTriggerActionKind::Notify;
            dialog.case_insensitive = false;
            dialog.once = false;
            dialog.error = None;
            dialog.notice = None;
            for input in [
                &dialog.name_input,
                &dialog.pattern_input,
                &dialog.hosts_input,
                &dialog.groups_input,
                &dialog.notify_title_input,
                &dialog.notify_body_input,
                &dialog.highlight_label_input,
                &dialog.set_title_input,
                &dialog.send_text_input,
                &dialog.command_input,
            ] {
                input.update(cx, |state, cx| state.set_value("", window, cx));
            }
            dialog.delay_input.update(cx, |state, cx| {
                state.set_value("0", window, cx);
            });
            dialog.cooldown_input.update(cx, |state, cx| {
                state.set_value("0", window, cx);
            });
            dialog.highlight_color_input.update(cx, |state, cx| {
                state.set_value("yellow", window, cx);
            });
        }
    }

    pub(super) fn new_terminal_trigger_rule(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset_terminal_trigger_form(window, cx);
        cx.notify();
    }

    pub(super) fn edit_terminal_trigger_rule(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rule) = self
            .terminal_triggers
            .dialog
            .as_ref()
            .and_then(|dialog| dialog.draft_rules.get(index))
            .cloned()
        else {
            return;
        };
        let action = rule
            .actions
            .first()
            .cloned()
            .unwrap_or(OutputTriggerAction::Notify {
                title: String::new(),
                body: "$0".to_owned(),
            });
        let kind = match action {
            OutputTriggerAction::Notify { .. } => TerminalTriggerActionKind::Notify,
            OutputTriggerAction::Bell => TerminalTriggerActionKind::Bell,
            OutputTriggerAction::Highlight { .. } => TerminalTriggerActionKind::Highlight,
            OutputTriggerAction::SetTitle { .. } => TerminalTriggerActionKind::SetTitle,
            OutputTriggerAction::SendText { .. } => TerminalTriggerActionKind::SendText,
            OutputTriggerAction::RunLocalCommand { .. } => {
                TerminalTriggerActionKind::RunLocalCommand
            }
        };
        if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
            dialog.editing = Some(index);
            dialog.action_kind = kind;
            dialog.case_insensitive = rule.case_insensitive;
            dialog.once = rule.once;
            dialog.error = None;
            dialog.notice = None;
            dialog.name_input.update(cx, |state, cx| {
                state.set_value(rule.name.clone(), window, cx);
            });
            dialog.pattern_input.update(cx, |state, cx| {
                state.set_value(rule.pattern.clone(), window, cx);
            });
            dialog.hosts_input.update(cx, |state, cx| {
                state.set_value(rule.scope.hosts.join(", "), window, cx);
            });
            dialog.groups_input.update(cx, |state, cx| {
                state.set_value(rule.scope.groups.join(", "), window, cx);
            });
            dialog.delay_input.update(cx, |state, cx| {
                state.set_value(rule.delay_ms.to_string(), window, cx);
            });
            dialog.cooldown_input.update(cx, |state, cx| {
                state.set_value(rule.cooldown_ms.to_string(), window, cx);
            });
            dialog.notify_title_input.update(cx, |state, cx| {
                state.set_value(
                    match &action {
                        OutputTriggerAction::Notify { title, .. } => title.clone(),
                        _ => String::new(),
                    },
                    window,
                    cx,
                );
            });
            dialog.notify_body_input.update(cx, |state, cx| {
                state.set_value(
                    match &action {
                        OutputTriggerAction::Notify { body, .. } => body.clone(),
                        _ => String::new(),
                    },
                    window,
                    cx,
                );
            });
            dialog.highlight_color_input.update(cx, |state, cx| {
                state.set_value(
                    match &action {
                        OutputTriggerAction::Highlight { color, .. } => color.clone(),
                        _ => "yellow".to_owned(),
                    },
                    window,
                    cx,
                );
            });
            dialog.highlight_label_input.update(cx, |state, cx| {
                state.set_value(
                    match &action {
                        OutputTriggerAction::Highlight { label, .. } => {
                            label.clone().unwrap_or_default()
                        }
                        _ => String::new(),
                    },
                    window,
                    cx,
                );
            });
            dialog.set_title_input.update(cx, |state, cx| {
                state.set_value(
                    match &action {
                        OutputTriggerAction::SetTitle { title } => title.clone(),
                        _ => String::new(),
                    },
                    window,
                    cx,
                );
            });
            dialog.send_text_input.update(cx, |state, cx| {
                state.set_value(
                    match &action {
                        OutputTriggerAction::SendText { text } => text.clone(),
                        _ => String::new(),
                    },
                    window,
                    cx,
                );
            });
            dialog.command_input.update(cx, |state, cx| {
                state.set_value(
                    match &action {
                        OutputTriggerAction::RunLocalCommand { command } => command.clone(),
                        _ => String::new(),
                    },
                    window,
                    cx,
                );
            });
        }
        cx.notify();
    }

    pub(super) fn toggle_terminal_trigger_draft_enabled(
        &mut self,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(rule) = self
            .terminal_triggers
            .dialog
            .as_mut()
            .and_then(|dialog| dialog.draft_rules.get_mut(index))
        {
            rule.enabled = !rule.enabled;
            if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
                dialog.error = None;
                dialog.notice = None;
            }
            cx.notify();
        }
    }

    pub(super) fn delete_terminal_trigger_draft_rule(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let removed_editing = self
            .terminal_triggers
            .dialog
            .as_ref()
            .is_some_and(|dialog| dialog.editing == Some(index));
        if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
            if index >= dialog.draft_rules.len() {
                return;
            }
            dialog.draft_rules.remove(index);
            if let Some(editing) = dialog.editing {
                if editing == index {
                    dialog.editing = None;
                } else if editing > index {
                    dialog.editing = Some(editing - 1);
                }
            }
            dialog.notice = Some("已从草稿删除规则；点击「保存」后生效".to_owned());
            dialog.error = None;
        }
        if removed_editing {
            self.reset_terminal_trigger_form(window, cx);
        }
        cx.notify();
    }

    pub(super) fn set_terminal_trigger_dialog_flag(
        &mut self,
        case_insensitive: bool,
        value: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
            if case_insensitive {
                dialog.case_insensitive = value;
            } else {
                dialog.once = value;
            }
            dialog.error = None;
            cx.notify();
        }
    }

    pub(super) fn set_terminal_trigger_action_kind(
        &mut self,
        kind: TerminalTriggerActionKind,
        cx: &mut Context<Self>,
    ) {
        if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
            dialog.action_kind = kind;
            dialog.error = None;
            cx.notify();
        }
    }

    pub(super) fn import_terminal_triggers_from_dialog(&mut self, cx: &mut Context<Self>) {
        let json = self
            .terminal_triggers
            .dialog
            .as_ref()
            .map(|dialog| dialog.json_input.read(cx).value().to_string())
            .unwrap_or_default();
        match parse_terminal_trigger_import(&json) {
            Ok(rules) => {
                let dangerous = rules
                    .iter()
                    .filter(|rule| rule_has_dangerous_action(rule) && !rule.enabled)
                    .count();
                let count = rules.len();
                if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
                    dialog.draft_rules = rules;
                    dialog.editing = None;
                    dialog.error = None;
                    dialog.notice = Some(if dangerous > 0 {
                        format!(
                            "已导入 {count} 条规则；{dangerous} 条含发送文本/本地命令的危险规则已强制禁用"
                        )
                    } else {
                        format!("已导入 {count} 条规则到草稿；点击「保存」后持久化")
                    });
                }
                cx.notify();
            }
            Err(error) => {
                if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
                    dialog.error = Some(format!("导入失败：{error}"));
                    dialog.notice = None;
                }
                cx.notify();
            }
        }
    }

    pub(super) fn export_terminal_triggers_from_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rules = self
            .terminal_triggers
            .dialog
            .as_ref()
            .map(|dialog| dialog.draft_rules.clone())
            .unwrap_or_default();
        match export_rules_json(&rules) {
            Ok(json) => {
                if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
                    dialog.json_input.update(cx, |state, cx| {
                        state.set_value(json.clone(), window, cx);
                    });
                    dialog.notice = Some(format!(
                        "已导出 {} 条草稿规则 JSON（不包含工作区凭据）",
                        rules.len()
                    ));
                    dialog.error = None;
                }
                cx.notify();
            }
            Err(error) => {
                if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
                    dialog.error = Some(format!("导出失败：{error}"));
                    dialog.notice = None;
                }
                cx.notify();
            }
        }
    }

    pub(super) fn save_terminal_triggers_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((mut rules, editing, form_rule)) =
            self.terminal_triggers.dialog.as_ref().map(|dialog| {
                let editing = dialog.editing;
                let form_rule = terminal_trigger_rule_from_dialog(dialog, cx, editing);
                (dialog.draft_rules.clone(), editing, form_rule)
            })
        else {
            return;
        };
        let form_rule = match form_rule {
            Ok(rule) => rule,
            Err(message) => {
                if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
                    dialog.error = Some(message);
                    dialog.notice = None;
                }
                cx.notify();
                return;
            }
        };
        if let Some(rule) = form_rule {
            if let Some(index) = editing {
                let Some(slot) = rules.get_mut(index) else {
                    if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
                        dialog.error = Some("正在编辑的规则已不存在，请重新选择".to_owned());
                    }
                    cx.notify();
                    return;
                };
                *slot = rule;
            } else {
                let mut rule = rule;
                rule.id = next_terminal_trigger_id(&rules);
                rules.push(rule);
            }
        }
        if rules.len() > MAX_RUNTIME_TRIGGER_RULES {
            if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
                dialog.error = Some(format!("最多允许 {MAX_RUNTIME_TRIGGER_RULES} 条触发器规则"));
                dialog.notice = None;
            }
            cx.notify();
            return;
        }
        if let Err(error) = validate_trigger_rules(&rules) {
            if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
                dialog.error = Some(format!("规则校验失败：{error}"));
                dialog.notice = None;
            }
            cx.notify();
            return;
        }
        let preview = !self.is_runtime_open();
        if !preview
            && let Some(runtime) = self.open_runtime()
            && let Err(error) = runtime.save_terminal_triggers_blocking(rules.clone())
        {
            if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
                dialog.error = Some(format!("保存失败 ({}): {error}", error.code()));
                dialog.notice = None;
            }
            cx.notify();
            return;
        }
        if let Err(error) = self.terminal_triggers.apply_rules(rules.clone()) {
            if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
                dialog.error = Some(format!("应用规则失败：{error}"));
                dialog.notice = None;
            }
            cx.notify();
            return;
        }
        self.terminal_triggers.dialog = None;
        self.model.activity = if preview {
            format!(
                "预览模式：{} 条触发器规则仅保存在当前窗口，未写入数据库或执行本地命令",
                rules.len()
            )
        } else {
            format!("已加密保存 {} 条终端触发器规则", rules.len())
        };
        let _ = window;
        cx.notify();
    }

    pub(super) fn clear_terminal_trigger_events(&mut self, cx: &mut Context<Self>) {
        self.terminal_triggers.history.clear();
        self.terminal_triggers.notifications.clear();
        self.terminal_triggers.latest_notification = None;
        self.terminal_triggers.latest_highlight = None;
        if let Some(dialog) = self.terminal_triggers.dialog.as_mut() {
            dialog.notice = Some("已清空当前窗口中的触发器事件与通知".to_owned());
            dialog.error = None;
        }
        self.model.activity = "已清空终端触发器事件与通知".to_owned();
        cx.notify();
    }

    pub(super) fn reset_terminal_trigger_demo(&mut self, cx: &mut Context<Self>) {
        if self.is_runtime_open() {
            return;
        }
        let rules = demo_terminal_trigger_rules();
        if self.terminal_triggers.apply_rules(rules.clone()).is_ok()
            && let Some(dialog) = self.terminal_triggers.dialog.as_mut()
        {
            dialog.draft_rules = rules;
            dialog.editing = None;
            dialog.error = None;
            dialog.notice = Some("已重置为预览演示规则（仅内存）".to_owned());
        }
        cx.notify();
    }
}

fn next_terminal_trigger_id(rules: &[OutputTriggerRule]) -> String {
    let mut index = 1usize;
    loop {
        let candidate = format!("trigger-{index}");
        if !rules.iter().any(|rule| rule.id == candidate) {
            return candidate;
        }
        index += 1;
    }
}

fn terminal_trigger_rule_from_dialog(
    dialog: &TerminalTriggerDialog,
    cx: &App,
    editing: Option<usize>,
) -> Result<Option<OutputTriggerRule>, String> {
    let pattern = dialog.pattern_input.read(cx).value().to_string();
    let name = dialog.name_input.read(cx).value().trim().to_owned();
    let hosts_value = dialog.hosts_input.read(cx).value().to_string();
    let groups_value = dialog.groups_input.read(cx).value().to_string();
    let delay_value = dialog.delay_input.read(cx).value().to_string();
    let cooldown_value = dialog.cooldown_input.read(cx).value().to_string();
    let hosts = parse_terminal_trigger_scope(&hosts_value, "Host 作用域")?;
    let groups = parse_terminal_trigger_scope(&groups_value, "分组作用域")?;
    let delay_ms = parse_terminal_trigger_millis(&delay_value, "延迟")?;
    let cooldown_ms = parse_terminal_trigger_millis(&cooldown_value, "冷却")?;
    if editing.is_none()
        && pattern.trim().is_empty()
        && name.is_empty()
        && hosts.is_empty()
        && groups.is_empty()
        && delay_ms == 0
        && cooldown_ms == 0
    {
        return Ok(None);
    }
    if pattern.trim().is_empty() {
        return Err("请填写触发器正则表达式".to_owned());
    }
    let action = match dialog.action_kind {
        TerminalTriggerActionKind::Notify => OutputTriggerAction::Notify {
            title: dialog.notify_title_input.read(cx).value().to_string(),
            body: dialog.notify_body_input.read(cx).value().to_string(),
        },
        TerminalTriggerActionKind::Bell => OutputTriggerAction::Bell,
        TerminalTriggerActionKind::Highlight => OutputTriggerAction::Highlight {
            range: orbit_terminal::OutputTriggerRange::Match,
            color: dialog
                .highlight_color_input
                .read(cx)
                .value()
                .trim()
                .to_owned(),
            label: {
                let label = dialog
                    .highlight_label_input
                    .read(cx)
                    .value()
                    .trim()
                    .to_owned();
                (!label.is_empty()).then_some(label)
            },
        },
        TerminalTriggerActionKind::SetTitle => OutputTriggerAction::SetTitle {
            title: dialog.set_title_input.read(cx).value().to_string(),
        },
        TerminalTriggerActionKind::SendText => OutputTriggerAction::SendText {
            text: dialog.send_text_input.read(cx).value().to_string(),
        },
        TerminalTriggerActionKind::RunLocalCommand => OutputTriggerAction::RunLocalCommand {
            command: dialog.command_input.read(cx).value().to_string(),
        },
    };
    let id = editing
        .and_then(|index| dialog.draft_rules.get(index))
        .map(|rule| rule.id.clone())
        .unwrap_or_else(|| "pending-new-trigger".to_owned());
    let enabled = editing
        .and_then(|index| dialog.draft_rules.get(index))
        .map(|rule| rule.enabled)
        .unwrap_or(true);
    let rule = OutputTriggerRule {
        id,
        name: if name.is_empty() {
            "未命名触发器".to_owned()
        } else {
            name
        },
        enabled,
        pattern,
        case_insensitive: dialog.case_insensitive,
        actions: vec![action],
        scope: OutputTriggerScope { hosts, groups },
        once: dialog.once,
        delay_ms,
        cooldown_ms,
    };
    rule.validate()
        .map_err(|error| format!("触发器校验失败：{error}"))?;
    Ok(Some(rule))
}

fn parse_terminal_trigger_scope(value: &str, label: &str) -> Result<Vec<String>, String> {
    let patterns = value
        .split([',', '\n', '，'])
        .map(str::trim)
        .filter(|pattern| !pattern.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if patterns.len() > orbit_terminal::MAX_TRIGGER_SCOPE_PATTERNS {
        return Err(format!(
            "{label}最多允许 {} 项",
            orbit_terminal::MAX_TRIGGER_SCOPE_PATTERNS
        ));
    }
    for pattern in &patterns {
        if pattern.len() > orbit_terminal::MAX_TRIGGER_SCOPE_PATTERN_BYTES
            || pattern.chars().any(char::is_control)
        {
            return Err(format!("{label}包含过长项或控制字符"));
        }
    }
    Ok(patterns)
}

fn parse_terminal_trigger_millis(value: &str, label: &str) -> Result<u64, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(0);
    }
    let millis = value
        .parse::<u64>()
        .map_err(|_| format!("{label}必须是 0–86400000 的整数毫秒"))?;
    if millis > orbit_terminal::MAX_TRIGGER_DELAY_MS {
        return Err(format!("{label}不能超过 86400000 毫秒"));
    }
    Ok(millis)
}

impl OrbitShell {
    pub(super) fn terminal_trigger_command_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(request) = self.terminal_triggers.pending_command().cloned() else {
            return div().into_any_element();
        };
        let preview = !self.is_runtime_open();
        let active_count = self.terminal_triggers.active_commands.len();
        let pending_count = self.terminal_triggers.pending_commands.len();
        let error = self.terminal_triggers.command_error.clone();
        let request_id = request.id;
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CE6))
            .child(
                v_flex()
                    .id("terminal-trigger-command-dialog")
                    .w(px(600.))
                    .max_h(px(680.))
                    .overflow_hidden()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::warning().opacity(0.48))
                    .bg(theme::surface())
                    .test_support()
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(11.))
                            .px(px(18.))
                            .py(px(15.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(IconName::CircleAlert, theme::warning(), 36.))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child("确认执行触发器本地命令"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(theme::text_muted())
                                            .child("本地命令不会静默执行；请检查脱敏后的命令后再确认。"),
                                    ),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("terminal-trigger-command-body")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .px(px(18.))
                            .py(px(15.))
                            .gap(px(10.))
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(px(8.))
                                    .flex_wrap()
                                    .child(terminal_trigger_meta_chip(
                                        "terminal-trigger-command-rule",
                                        format!("规则 · {}", request.rule_name),
                                    ))
                                    .child(terminal_trigger_meta_chip(
                                        "terminal-trigger-command-session",
                                        format!("会话 · {}", request.session_label),
                                    ))
                                    .child(terminal_trigger_meta_chip(
                                        "terminal-trigger-command-time",
                                        format!(
                                            "触发 · {}",
                                            format_command_time(
                                                request.at_ms.min(i64::MAX as u64) as i64
                                            )
                                        ),
                                    )),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_medium()
                                            .text_color(theme::text_muted())
                                            .child("脱敏后的命令"),
                                    )
                                    .child(
                                        div()
                                            .id("terminal-trigger-command-preview")
                                            .w_full()
                                            .p(px(11.))
                                            .rounded(px(8.))
                                            .border_1()
                                            .border_color(theme::hairline())
                                            .bg(theme::terminal_bg())
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_size(px(12.))
                                            .text_color(theme::text_strong())
                                            .child(request.redacted_command.clone())
                                            .test_support(),
                                    ),
                            )
                            .when(preview, |this| {
                                this.child(
                                    div()
                                        .id("terminal-trigger-command-preview-warning")
                                        .w_full()
                                        .p(px(10.))
                                        .rounded(px(8.))
                                        .bg(theme::accent().opacity(0.10))
                                        .border_1()
                                        .border_color(theme::accent().opacity(0.30))
                                        .text_size(px(11.5))
                                        .text_color(theme::accent())
                                        .child("预览模式：确认后也不会执行本地命令，不会发送网络请求或写入数据库。"),
                                )
                            })
                            .child(
                                v_flex()
                                    .w_full()
                                    .p(px(10.))
                                    .gap(px(4.))
                                    .rounded(px(8.))
                                    .bg(theme::warning().opacity(0.07))
                                    .border_1()
                                    .border_color(theme::warning().opacity(0.20))
                                    .text_size(px(10.5))
                                    .text_color(theme::text_muted())
                                    .child("执行边界：Unix 使用 /bin/sh -c，Windows 使用 cmd /C；环境变量仅保留安全白名单。")
                                    .child("每个窗口最多同时运行 4 条；30 秒超时；输出上限 16 KB，且输出不会写入日志或历史。")
                                    .child("命令中的密码、Token、Secret、Authorization 等敏感参数会在确认层和记录中脱敏。"),
                            )
                            .when_some(error, |this, error| {
                                this.child(
                                    div()
                                        .id("terminal-trigger-command-error")
                                        .w_full()
                                        .p(px(9.))
                                        .rounded(px(8.))
                                        .bg(theme::danger().opacity(0.10))
                                        .text_size(px(11.5))
                                        .text_color(theme::danger())
                                        .child(error)
                                        .test_support(),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child(format!(
                                        "正在运行 {} / {} · 等待确认 {} 条 · 取消将立即丢弃当前请求",
                                        active_count,
                                        MAX_TERMINAL_TRIGGER_CONCURRENT_COMMANDS,
                                        pending_count
                                    )),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_end()
                            .gap(px(8.))
                            .px(px(18.))
                            .py(px(12.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                Button::new("terminal-trigger-command-cancel")
                                    .ghost()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.cancel_terminal_trigger_command(request_id, cx);
                                    }))
                                    .label("取消（不执行）"),
                            )
                            .child(
                                Button::new("terminal-trigger-command-confirm")
                                    .danger()
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm_terminal_trigger_command(request_id, cx);
                                    }))
                                    .label(if preview {
                                        "确认（预览模式不执行）"
                                    } else {
                                        "确认执行本地命令"
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn terminal_triggers_dialog_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(dialog) = self.terminal_triggers.dialog.as_ref() else {
            return div().into_any_element();
        };
        let preview = !self.is_runtime_open();
        let runtime_count = self.terminal_triggers.rules.len();

        let rule_rows = if dialog.draft_rules.is_empty() {
            div()
                .id("terminal-trigger-rule-empty")
                .w_full()
                .p(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme::hairline_soft())
                .text_size(px(11.5))
                .text_color(theme::text_faint())
                .child("尚无触发器规则。填写下方表单并点击「保存」即可创建第一条规则。")
                .test_support()
                .into_any_element()
        } else {
            let rows = dialog
                .draft_rules
                .iter()
                .enumerate()
                .map(|(index, rule)| {
                    let enabled = rule.enabled;
                    let dangerous = rule.actions.iter().any(|action| {
                        matches!(
                            action,
                            OutputTriggerAction::SendText { .. }
                                | OutputTriggerAction::RunLocalCommand { .. }
                        )
                    });
                    let action_summary = rule
                        .actions
                        .iter()
                        .map(|action| match action {
                            OutputTriggerAction::Notify { title, .. } => {
                                if title.trim().is_empty() {
                                    "应用内通知".to_owned()
                                } else {
                                    format!("通知 · {title}")
                                }
                            }
                            OutputTriggerAction::Bell => "响铃提示".to_owned(),
                            OutputTriggerAction::Highlight { color, label, .. } => {
                                format!("高亮 · {} · {}", label.as_deref().unwrap_or("匹配"), color)
                            }
                            OutputTriggerAction::SetTitle { title } => {
                                format!("临时标题 · {title}")
                            }
                            OutputTriggerAction::SendText { .. } => "发送文本".to_owned(),
                            OutputTriggerAction::RunLocalCommand { .. } => {
                                "本地命令（必须确认）".to_owned()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" / ");
                    let scope_label =
                        match (rule.scope.hosts.is_empty(), rule.scope.groups.is_empty()) {
                            (true, true) => "作用域：任意会话".to_owned(),
                            (false, true) => {
                                format!("Host：{}", rule.scope.hosts.join(", "))
                            }
                            (true, false) => {
                                format!("分组：{}", rule.scope.groups.join(", "))
                            }
                            (false, false) => format!(
                                "Host：{} · 分组：{}",
                                rule.scope.hosts.join(", "),
                                rule.scope.groups.join(", ")
                            ),
                        };
                    let editing_this = dialog.editing == Some(index);
                    v_flex()
                        .id(format!("terminal-trigger-rule-{index}"))
                        .w_full()
                        .p(px(10.))
                        .gap(px(6.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if editing_this {
                            theme::accent().opacity(0.55)
                        } else {
                            theme::hairline_soft()
                        })
                        .bg(if editing_this {
                            theme::accent().opacity(0.06)
                        } else {
                            theme::terminal_bg().opacity(0.55)
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .gap(px(8.))
                                .items_center()
                                .child(
                                    div()
                                        .id(format!("terminal-trigger-toggle-{index}"))
                                        .h(px(24.))
                                        .px(px(7.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(if enabled {
                                            theme::success().opacity(0.40)
                                        } else {
                                            theme::hairline()
                                        })
                                        .bg(if enabled {
                                            theme::success().opacity(0.12)
                                        } else {
                                            theme::surface()
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_terminal_trigger_draft_enabled(index, cx);
                                        }))
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(if enabled {
                                                    theme::success()
                                                } else {
                                                    theme::text_faint()
                                                })
                                                .child(if enabled {
                                                    "已启用"
                                                } else {
                                                    "已禁用"
                                                }),
                                        )
                                        .test_support(),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(12.5))
                                        .font_medium()
                                        .text_color(theme::text_strong())
                                        .child(rule.name.clone()),
                                )
                                .when(dangerous, |this| {
                                    this.child(terminal_trigger_badge(
                                        format!("terminal-trigger-danger-{index}"),
                                        "需确认/显式启用",
                                        theme::warning(),
                                    ))
                                })
                                .when(rule.once, |this| {
                                    this.child(terminal_trigger_badge(
                                        format!("terminal-trigger-once-badge-{index}"),
                                        "仅一次",
                                        theme::accent(),
                                    ))
                                })
                                .when(rule.delay_ms > 0, |this| {
                                    this.child(terminal_trigger_badge(
                                        format!("terminal-trigger-delay-badge-{index}"),
                                        format!("延迟 {} ms", rule.delay_ms),
                                        theme::text_muted(),
                                    ))
                                })
                                .child(
                                    Button::new(format!("terminal-trigger-edit-{index}"))
                                        .ghost()
                                        .size(px(26.))
                                        .rounded(px(6.))
                                        .tooltip("编辑规则")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.edit_terminal_trigger_rule(index, window, cx);
                                        }))
                                        .child(theme::icon(
                                            IconName::Pencil,
                                            12.,
                                            theme::text_muted(),
                                        )),
                                )
                                .child(
                                    Button::new(format!("terminal-trigger-delete-{index}"))
                                        .ghost()
                                        .size(px(26.))
                                        .rounded(px(6.))
                                        .tooltip("从草稿删除")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.delete_terminal_trigger_draft_rule(
                                                index, window, cx,
                                            );
                                        }))
                                        .child(theme::icon(
                                            IconName::Trash,
                                            12.,
                                            theme::text_muted(),
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(px(11.))
                                .text_color(theme::text_body())
                                .child(format!("/{}/", rule.pattern)),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme::text_muted())
                                .child(format!("{action_summary} · {scope_label}")),
                        )
                        .test_support()
                })
                .collect::<Vec<_>>();
            v_flex()
                .id("terminal-trigger-rule-list")
                .w_full()
                .gap(px(7.))
                .children(rows)
                .into_any_element()
        };

        let action_buttons = TerminalTriggerActionKind::ALL
            .into_iter()
            .map(|kind| {
                let selected = dialog.action_kind == kind;
                div()
                    .id(format!("terminal-trigger-action-{}", kind.id()))
                    .h(px(27.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if selected {
                        theme::accent().opacity(0.55)
                    } else {
                        theme::hairline_soft()
                    })
                    .bg(if selected {
                        theme::accent().opacity(0.12)
                    } else {
                        theme::surface()
                    })
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::surface_raised()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_terminal_trigger_action_kind(kind, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(if selected {
                                theme::text_strong()
                            } else {
                                theme::text_muted()
                            })
                            .child(kind.label()),
                    )
                    .test_support()
            })
            .collect::<Vec<_>>();

        let notification_rows = if self.terminal_triggers.notifications.is_empty() {
            vec![terminal_trigger_empty_row(
                "terminal-trigger-notifications-empty",
                "暂无应用内通知；Notify 动作会在此和终端顶部通知条展示。",
            )]
        } else {
            self.terminal_triggers
                .notifications
                .iter()
                .rev()
                .take(8)
                .map(|notice| {
                    h_flex()
                        .id(format!("terminal-trigger-notification-{}", notice.id))
                        .w_full()
                        .p(px(8.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(7.))
                        .bg(theme::accent().opacity(0.06))
                        .child(theme::icon(IconName::Zap, 11., theme::accent()))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(11.))
                                .text_color(theme::text_body())
                                .child(format!(
                                    "{} · {} · {} — {}",
                                    notice.session_label,
                                    notice.rule_name,
                                    notice.title,
                                    notice.body
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child(format_command_time(
                                    notice.at_ms.min(i64::MAX as u64) as i64
                                )),
                        )
                        .test_support()
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        };

        let history_rows = if self.terminal_triggers.history.is_empty() {
            vec![terminal_trigger_empty_row(
                "terminal-trigger-history-empty",
                "暂无触发事件。匹配输出后，通知、响铃、高亮、标题和发送状态会记录在这里。",
            )]
        } else {
            self.terminal_triggers
                .history
                .iter()
                .rev()
                .take(40)
                .map(|entry| {
                    let tone = entry
                        .color
                        .as_deref()
                        .map(trigger_highlight_color)
                        .unwrap_or_else(|| match entry.kind {
                            TerminalTriggerRecordKind::Notify => theme::accent(),
                            TerminalTriggerRecordKind::Bell => theme::warning(),
                            TerminalTriggerRecordKind::Highlight => theme::warning(),
                            TerminalTriggerRecordKind::SetTitle => theme::success(),
                            TerminalTriggerRecordKind::SendText => theme::accent_bright(),
                            TerminalTriggerRecordKind::LocalCommand => theme::warning(),
                        });
                    v_flex()
                        .id(format!("terminal-trigger-event-{}", entry.id))
                        .w_full()
                        .p(px(8.))
                        .gap(px(3.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(theme::hairline_soft())
                        .bg(theme::terminal_bg().opacity(0.55))
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(6.))
                                .child(div().size(px(6.)).rounded(px(999.)).bg(tone))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(10.))
                                        .font_medium()
                                        .text_color(tone)
                                        .child(entry.kind.label()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(11.))
                                        .text_color(theme::text_body())
                                        .child(entry.summary.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(theme::text_faint())
                                        .child(format_command_time(
                                            entry.at_ms.min(i64::MAX as u64) as i64,
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child(format!(
                                    "{} · {} · {}",
                                    entry.session_label, entry.rule_name, entry.rule_id
                                )),
                        )
                        .when(!entry.detail.trim().is_empty(), |this| {
                            this.child(
                                div()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(px(10.))
                                    .text_color(theme::text_muted())
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(entry.detail.clone()),
                            )
                        })
                        .test_support()
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        };

        let active_rows = self
            .terminal_triggers
            .active_commands
            .iter()
            .map(|active| {
                let cancelling = active.cancel.load(Ordering::SeqCst);
                let execution_id = active.id;
                h_flex()
                    .id(format!("terminal-trigger-active-command-{}", active.id))
                    .w_full()
                    .p(px(8.))
                    .gap(px(8.))
                    .items_center()
                    .rounded(px(7.))
                    .bg(theme::warning().opacity(0.07))
                    .child(theme::icon(IconName::Clock, 11., theme::warning()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(10.5))
                            .text_color(theme::text_body())
                            .child(format!(
                                "{} · {}",
                                active.rule_name, active.redacted_command
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child(if cancelling {
                                "正在取消…"
                            } else {
                                "运行中"
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child(format_command_time(
                                active.started_at_ms.min(i64::MAX as u64) as i64,
                            )),
                    )
                    .child(
                        Button::new(format!("terminal-trigger-command-stop-{execution_id}"))
                            .ghost()
                            .h(px(24.))
                            .px(px(7.))
                            .rounded(px(6.))
                            .disabled(cancelling)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.cancel_active_terminal_trigger_command(execution_id, cx);
                            }))
                            .label("取消"),
                    )
                    .test_support()
            })
            .collect::<Vec<_>>();

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CE0))
            .child(
                v_flex()
                    .id("terminal-triggers-dialog")
                    .w(px(980.))
                    .max_h(px(840.))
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
                            .py(px(13.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(IconName::Zap, theme::accent(), 34.))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child("终端输出触发器"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child(format!(
                                                "{} 条草稿 · 当前生效 {} 条 · 规则上限 {} 条 · 事件历史上限 {}/会话",
                                                dialog.draft_rules.len(),
                                                runtime_count,
                                                MAX_RUNTIME_TRIGGER_RULES,
                                                MAX_TERMINAL_TRIGGER_HISTORY_PER_SESSION
                                            )),
                                    ),
                            )
                            .when(
                                !self.terminal_triggers.history.is_empty()
                                    || !self.terminal_triggers.notifications.is_empty(),
                                |this| {
                                    this.child(
                                        Button::new("terminal-trigger-clear-events")
                                            .ghost()
                                            .h(px(28.))
                                            .px(px(9.))
                                            .rounded(px(7.))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.clear_terminal_trigger_events(cx);
                                            }))
                                            .label("清空事件与通知"),
                                    )
                                },
                            )
                            .child(
                                div()
                                    .id("terminal-triggers-close")
                                    .size(px(28.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(8.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_terminal_triggers_dialog(cx);
                                    }))
                                    .child(theme::icon(IconName::X, 15., theme::text_muted()))
                                    .test_support(),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("terminal-triggers-body")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .px(px(18.))
                            .py(px(14.))
                            .gap(px(12.))
                            .test_support()
                            .when(preview, |this| {
                                this.child(
                                    div()
                                        .id("terminal-trigger-preview-banner")
                                        .w_full()
                                        .p(px(9.))
                                        .rounded(px(8.))
                                        .bg(theme::accent().opacity(0.10))
                                        .border_1()
                                        .border_color(theme::accent().opacity(0.28))
                                        .text_size(px(11.))
                                        .text_color(theme::accent())
                                        .child("预览模式：规则编辑、导入导出与触发演示均可操作，但不会执行本地命令、发送网络请求或写入数据库。")
                                        .test_support(),
                                )
                            })
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(8.))
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .text_size(px(12.5))
                                                    .font_semibold()
                                                    .text_color(theme::text_strong())
                                                    .child("规则列表"),
                                            )
                                            .child(div().flex_1())
                                            .child(
                                                Button::new("terminal-trigger-new")
                                                    .ghost()
                                                    .h(px(28.))
                                                    .px(px(9.))
                                                    .rounded(px(7.))
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.new_terminal_trigger_rule(
                                                                window, cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(
                                                        h_flex()
                                                            .items_center()
                                                            .gap(px(5.))
                                                            .child(theme::icon(
                                                                IconName::Plus,
                                                                12.,
                                                                theme::text_muted(),
                                                            ))
                                                            .child(
                                                                div()
                                                                    .text_size(px(10.5))
                                                                    .text_color(theme::text_muted())
                                                                    .child("新增规则"),
                                                            ),
                                                    ),
                                            ),
                                    )
                                    .child(rule_rows),
                            )
                            .child(
                                v_flex()
                                    .id("terminal-trigger-editor")
                                    .w_full()
                                    .p(px(12.))
                                    .gap(px(10.))
                                    .rounded(px(10.))
                                    .border_1()
                                    .border_color(theme::hairline())
                                    .bg(theme::surface_raised().opacity(0.42))
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .font_semibold()
                                                    .text_color(theme::text_strong())
                                                    .child(if let Some(index) = dialog.editing {
                                                        format!("编辑规则 #{}", index + 1)
                                                    } else {
                                                        "新增规则".to_owned()
                                                    }),
                                            )
                                            .child(div().flex_1())
                                            .when(preview, |this| {
                                                this.child(
                                                    Button::new("terminal-trigger-reset-demo")
                                                        .ghost()
                                                        .h(px(26.))
                                                        .px(px(8.))
                                                        .rounded(px(6.))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.reset_terminal_trigger_demo(cx);
                                                        }))
                                                        .label("重置演示规则"),
                                                )
                                            }),
                                    )
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .gap(px(10.))
                                            .items_start()
                                            .child(
                                                div().w(px(220.)).flex_shrink_0().child(
                                                    terminal_form_field(
                                                        "规则名称",
                                                        Input::new(&dialog.name_input)
                                                            .id("terminal-trigger-name")
                                                            .w_full(),
                                                    ),
                                                ),
                                            )
                                            .child(
                                                div().flex_1().min_w(px(0.)).child(
                                                    terminal_form_field(
                                                        "正则表达式（Rust regex）",
                                                        Input::new(&dialog.pattern_input)
                                                            .id("terminal-trigger-pattern")
                                                            .w_full(),
                                                    ),
                                                ),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .gap(px(10.))
                                            .items_start()
                                            .child(
                                                div().flex_1().min_w(px(0.)).child(
                                                    terminal_form_field(
                                                        "Host 作用域（通配符 * / ?，逗号分隔）",
                                                        Input::new(&dialog.hosts_input)
                                                            .id("terminal-trigger-scope-hosts")
                                                            .w_full(),
                                                    ),
                                                ),
                                            )
                                            .child(
                                                div().flex_1().min_w(px(0.)).child(
                                                    terminal_form_field(
                                                        "分组作用域（逗号分隔）",
                                                        Input::new(&dialog.groups_input)
                                                            .id("terminal-trigger-scope-groups")
                                                            .w_full(),
                                                    ),
                                                ),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .gap(px(10.))
                                            .items_start()
                                            .child(
                                                div().w(px(150.)).child(
                                                    terminal_form_field(
                                                        "延迟（毫秒）",
                                                        Input::new(&dialog.delay_input)
                                                            .id("terminal-trigger-delay-ms")
                                                            .w_full(),
                                                    ),
                                                ),
                                            )
                                            .child(
                                                div().w(px(150.)).child(
                                                    terminal_form_field(
                                                        "冷却（毫秒）",
                                                        Input::new(&dialog.cooldown_input)
                                                            .id("terminal-trigger-cooldown-ms")
                                                            .w_full(),
                                                    ),
                                                ),
                                            )
                                            .child(
                                                div().flex_1().child(
                                                    terminal_form_field(
                                                        "匹配选项",
                                                        h_flex()
                                                            .w_full()
                                                            .gap(px(7.))
                                                            .child(
                                                                terminal_trigger_toggle_chip(
                                                                    "terminal-trigger-case-insensitive",
                                                                    dialog.case_insensitive,
                                                                    "忽略大小写",
                                                                    cx.listener(|this, _, _, cx| {
                                                                        this.set_terminal_trigger_dialog_flag(
                                                                            true,
                                                                            !this
                                                                                .terminal_triggers
                                                                                .dialog
                                                                                .as_ref()
                                                                                .is_some_and(|dialog| {
                                                                                    dialog.case_insensitive
                                                                                }),
                                                                            cx,
                                                                        );
                                                                    }),
                                                                ),
                                                            )
                                                            .child(
                                                                terminal_trigger_toggle_chip(
                                                                    "terminal-trigger-once",
                                                                    dialog.once,
                                                                    "每会话仅触发一次",
                                                                    cx.listener(|this, _, _, cx| {
                                                                        this.set_terminal_trigger_dialog_flag(
                                                                            false,
                                                                            !this
                                                                                .terminal_triggers
                                                                                .dialog
                                                                                .as_ref()
                                                                                .is_some_and(|dialog| {
                                                                                    dialog.once
                                                                                }),
                                                                            cx,
                                                                        );
                                                                    }),
                                                                ),
                                                            ),
                                                    ),
                                                ),
                                            ),
                                    )
                                    .child(
                                        terminal_form_field(
                                            "动作类型",
                                            h_flex()
                                                .w_full()
                                                .gap(px(6.))
                                                .flex_wrap()
                                                .children(action_buttons),
                                        ),
                                    )
                                    .when(
                                        dialog.action_kind == TerminalTriggerActionKind::Notify,
                                        |this| {
                                            this.child(
                                                h_flex()
                                                    .w_full()
                                                    .gap(px(10.))
                                                    .items_start()
                                                    .child(
                                                        div().w(px(230.)).child(
                                                            terminal_form_field(
                                                                "通知标题",
                                                                Input::new(
                                                                    &dialog.notify_title_input,
                                                                )
                                                                .id("terminal-trigger-action-title")
                                                                .w_full(),
                                                            ),
                                                        ),
                                                    )
                                                    .child(
                                                        div().flex_1().min_w(px(0.)).child(
                                                            terminal_form_field(
                                                                "通知正文",
                                                                Input::new(
                                                                    &dialog.notify_body_input,
                                                                )
                                                                .id("terminal-trigger-action-body")
                                                                .w_full(),
                                                            ),
                                                        ),
                                                    ),
                                            )
                                        },
                                    )
                                    .when(
                                        dialog.action_kind == TerminalTriggerActionKind::Bell,
                                        |this| {
                                            this.child(
                                                div()
                                                    .w_full()
                                                    .text_size(px(11.))
                                                    .text_color(theme::text_muted())
                                                    .child("响铃动作只更新状态栏与事件历史，不调用不存在的系统音频 API。"),
                                            )
                                        },
                                    )
                                    .when(
                                        dialog.action_kind
                                            == TerminalTriggerActionKind::Highlight,
                                        |this| {
                                            this.child(
                                                h_flex()
                                                    .w_full()
                                                    .gap(px(10.))
                                                    .items_start()
                                                    .child(
                                                        div().w(px(180.)).child(
                                                            terminal_form_field(
                                                                "高亮颜色",
                                                                Input::new(
                                                                    &dialog
                                                                        .highlight_color_input,
                                                                )
                                                                .id("terminal-trigger-action-color")
                                                                .w_full(),
                                                            ),
                                                        ),
                                                    )
                                                    .child(
                                                        div().flex_1().min_w(px(0.)).child(
                                                            terminal_form_field(
                                                                "高亮标签（可选）",
                                                                Input::new(
                                                                    &dialog
                                                                        .highlight_label_input,
                                                                )
                                                                .id("terminal-trigger-action-label")
                                                                .w_full(),
                                                            ),
                                                        ),
                                                    )
                                                    .child(
                                                        div().flex_1().min_w(px(0.)).text_size(px(10.5))
                                                            .text_color(theme::text_faint())
                                                            .child("高亮会以标签、颜色点与匹配行摘录显示在终端通知条和事件历史中，不伪造像素级选区。"),
                                                    ),
                                            )
                                        },
                                    )
                                    .when(
                                        dialog.action_kind
                                            == TerminalTriggerActionKind::SetTitle,
                                        |this| {
                                            this.child(terminal_form_field(
                                                "临时显示标题（不覆盖用户命名，重连后恢复）",
                                                Input::new(&dialog.set_title_input)
                                                    .id("terminal-trigger-action-set-title")
                                                    .w_full(),
                                            ))
                                        },
                                    )
                                    .when(
                                        dialog.action_kind
                                            == TerminalTriggerActionKind::SendText,
                                        |this| {
                                            this.child(
                                                h_flex()
                                                    .w_full()
                                                    .gap(px(10.))
                                                    .items_start()
                                                    .child(
                                                        div().flex_1().min_w(px(0.)).child(
                                                            terminal_form_field(
                                                                "发送文本（仅启用规则执行；不会进入广播或命令记录）",
                                                                Input::new(
                                                                    &dialog.send_text_input,
                                                                )
                                                                .id("terminal-trigger-action-text")
                                                                .w_full(),
                                                            ),
                                                        ),
                                                    )
                                                    .child(
                                                        div().w(px(240.)).text_size(px(10.5))
                                                            .text_color(theme::warning())
                                                            .child("NUL、ESC 等控制字符会被过滤，换行标准化为 CR；JSON 导入后的此类规则默认禁用。"),
                                                    ),
                                            )
                                        },
                                    )
                                    .when(
                                        dialog.action_kind
                                            == TerminalTriggerActionKind::RunLocalCommand,
                                        |this| {
                                            this.child(
                                                h_flex()
                                                    .w_full()
                                                    .gap(px(10.))
                                                    .items_start()
                                                    .child(
                                                        div().flex_1().min_w(px(0.)).child(
                                                            terminal_form_field(
                                                                "本地命令（每次匹配都必须经确认层）",
                                                                Input::new(&dialog.command_input)
                                                                    .id("terminal-trigger-action-command")
                                                                    .w_full(),
                                                            ),
                                                        ),
                                                    )
                                                    .child(
                                                        div().w(px(240.)).text_size(px(10.5))
                                                            .text_color(theme::warning())
                                                            .child("不会静默执行；确认层展示脱敏命令，输出不写入历史；导入规则默认禁用。"),
                                                    ),
                                            )
                                        },
                                    )
                                    .when_some(dialog.error.clone(), |this, error| {
                                        this.child(
                                            div()
                                                .id("terminal-trigger-error")
                                                .w_full()
                                                .p(px(9.))
                                                .rounded(px(8.))
                                                .bg(theme::danger().opacity(0.10))
                                                .border_1()
                                                .border_color(theme::danger().opacity(0.25))
                                                .text_size(px(11.5))
                                                .text_color(theme::danger())
                                                .child(error)
                                                .test_support(),
                                        )
                                    })
                                    .when_some(dialog.notice.clone(), |this, notice| {
                                        this.child(
                                            div()
                                                .id("terminal-trigger-notice-message")
                                                .w_full()
                                                .p(px(9.))
                                                .rounded(px(8.))
                                                .bg(theme::accent().opacity(0.08))
                                                .text_size(px(11.5))
                                                .text_color(theme::accent())
                                                .child(notice)
                                                .test_support(),
                                        )
                                    })
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .gap(px(8.))
                                            .justify_end()
                                            .child(
                                                Button::new("terminal-trigger-new-inline")
                                                    .ghost()
                                                    .h(px(30.))
                                                    .px(px(10.))
                                                    .rounded(px(7.))
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.new_terminal_trigger_rule(
                                                                window, cx,
                                                            );
                                                        },
                                                    ))
                                                    .label("清空表单"),
                                            ),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .p(px(12.))
                                    .gap(px(8.))
                                    .rounded(px(10.))
                                    .border_1()
                                    .border_color(theme::hairline_soft())
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .font_semibold()
                                                    .text_color(theme::text_strong())
                                                    .child("导入 / 导出 JSON"),
                                            )
                                            .child(div().flex_1())
                                            .child(
                                                Button::new("terminal-trigger-export")
                                                    .ghost()
                                                    .h(px(28.))
                                                    .px(px(9.))
                                                    .rounded(px(7.))
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.export_terminal_triggers_from_dialog(
                                                                window, cx,
                                                            );
                                                        },
                                                    ))
                                                    .label("导出草稿"),
                                            )
                                            .child(
                                                Button::new("terminal-trigger-import")
                                                    .secondary()
                                                    .h(px(28.))
                                                    .px(px(9.))
                                                    .rounded(px(7.))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.import_terminal_triggers_from_dialog(cx);
                                                    }))
                                                    .label("导入草稿"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("terminal-trigger-json")
                                            .w_full()
                                            .child(
                                                Textarea::new(&dialog.json_input).w_full(),
                                            )
                                            .test_support(),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_faint())
                                            .child(format!(
                                                "支持 JSON 数组、triggers 包装与 iTerm2 子集；导入大小上限 {} KB、最多 {} 条。含发送文本或本地命令的规则导入后强制禁用，导出不包含工作区凭据。",
                                                MAX_TRIGGER_IMPORT_BYTES / 1024,
                                                MAX_RUNTIME_TRIGGER_RULES
                                            )),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(8.))
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .font_semibold()
                                                    .text_color(theme::text_strong())
                                                    .child("最近通知"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .text_color(theme::text_faint())
                                                    .child(format!(
                                                        "{} 条 · 通知限流 {} ms",
                                                        self.terminal_triggers.notifications.len(),
                                                        TERMINAL_TRIGGER_NOTICE_INTERVAL_MS
                                                    )),
                                            )
                                            .child(div().flex_1())
                                    )
                                    .child(
                                        v_flex()
                                            .id("terminal-trigger-notification-list")
                                            .w_full()
                                            .gap(px(5.))
                                            .children(notification_rows),
                                    ),
                            )
                            .when(!active_rows.is_empty(), move |this| {
                                this.child(
                                    v_flex()
                                        .id("terminal-trigger-active-command-list")
                                        .w_full()
                                        .gap(px(7.))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .font_semibold()
                                                .text_color(theme::text_strong())
                                                .child("运行中的触发器本地命令"),
                                        )
                                        .children(active_rows),
                                )
                            })
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(6.))
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .font_semibold()
                                                    .text_color(theme::text_strong())
                                                    .child("最近触发事件"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .text_color(theme::text_faint())
                                                    .child(format!(
                                                        "{} 条 · 每会话最多 {} 条",
                                                        self.terminal_triggers.history.len(),
                                                        MAX_TERMINAL_TRIGGER_HISTORY_PER_SESSION
                                                    )),
                                            ),
                                    )
                                    .child(
                                        v_flex()
                                            .id("terminal-trigger-history")
                                            .w_full()
                                            .gap(px(6.))
                                            .children(history_rows),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(10.))
                            .px(px(18.))
                            .py(px(12.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child(if preview {
                                        "预览模式：保存仅更新当前窗口内存，不写库、不发网络、不执行本地命令"
                                    } else {
                                        "规则使用工作区密钥加密保存到 ui.terminalTriggersEnc；导入不会覆盖磁盘，直到点击保存"
                                    }),
                            )
                            .child(
                                Button::new("terminal-trigger-cancel")
                                    .ghost()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_terminal_triggers_dialog(cx);
                                    }))
                                    .label("取消"),
                            )
                            .child(
                                Button::new("terminal-trigger-save")
                                    .primary()
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_terminal_triggers_dialog(window, cx);
                                    }))
                                    .label(if preview {
                                        "保存到预览窗口"
                                    } else {
                                        "保存并关闭"
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }
}

fn terminal_trigger_meta_chip(id: &'static str, label: String) -> AnyElement {
    div()
        .id(id)
        .px(px(8.))
        .py(px(3.))
        .rounded(px(6.))
        .bg(theme::surface_raised())
        .border_1()
        .border_color(theme::hairline_soft())
        .text_size(px(10.))
        .text_color(theme::text_muted())
        .child(label)
        .test_support()
        .into_any_element()
}

fn terminal_trigger_badge(id: String, label: impl Into<String>, tone: Hsla) -> AnyElement {
    div()
        .id(id)
        .px(px(5.))
        .py(px(2.))
        .rounded(px(5.))
        .bg(tone.opacity(0.12))
        .text_size(px(9.5))
        .text_color(tone)
        .child(label.into())
        .test_support()
        .into_any_element()
}

fn terminal_trigger_empty_row(id: &'static str, message: &'static str) -> AnyElement {
    div()
        .id(id)
        .w_full()
        .p(px(9.))
        .rounded(px(7.))
        .border_1()
        .border_color(theme::hairline_soft())
        .text_size(px(10.5))
        .text_color(theme::text_faint())
        .child(message)
        .test_support()
        .into_any_element()
}

fn terminal_trigger_toggle_chip(
    id: &'static str,
    active: bool,
    label: &'static str,
    listener: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .h(px(27.))
        .px(px(8.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .border_1()
        .border_color(if active {
            theme::accent().opacity(0.55)
        } else {
            theme::hairline_soft()
        })
        .bg(if active {
            theme::accent().opacity(0.12)
        } else {
            theme::surface()
        })
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_raised()))
        .on_click(listener)
        .child(
            div()
                .text_size(px(10.5))
                .text_color(if active {
                    theme::text_strong()
                } else {
                    theme::text_muted()
                })
                .child(label),
        )
        .test_support()
        .into_any_element()
}

#[cfg(test)]
mod terminal_feature_tests {
    use super::super::{LiveTerminal, OrbitShell, TerminalKind, TerminalStatus};
    use super::{
        TerminalCommandMatchKind, TerminalCustomTheme, TerminalKeywordHighlights,
        TerminalKeywordSpan, TerminalThemeChoice, find_terminal_keyword_spans,
        fuzzy_terminal_command_suggestions, load_terminal_layout, parse_terminal_hex_color,
        parse_terminal_keyword_lines, terminal_color_hex_string,
    };
    use crate::model::AppSection;
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;
    use orbit_runtime::{NativeRuntime, RuntimePaths};
    use orbit_terminal::{
        CommandBlock, CommandBlockStatus, TerminalConfig, TerminalEmulator, TerminalSize,
    };

    fn test_block(id: u64, command: &str, status: CommandBlockStatus) -> CommandBlock {
        CommandBlock {
            id,
            command: command.to_owned(),
            command_truncated: false,
            output: String::new(),
            output_truncated: false,
            output_range: Default::default(),
            cwd: Some("/srv".to_owned()),
            started_at_ms: id as i64 * 1_000,
            ended_at_ms: Some(id as i64 * 1_000 + 500),
            exit_code: Some(0),
            status,
        }
    }

    fn suggestion_test_blocks() -> Vec<CommandBlock> {
        vec![
            test_block(1, "git status", CommandBlockStatus::Succeeded),
            test_block(
                2,
                "git stash push --include-untracked",
                CommandBlockStatus::Failed,
            ),
            test_block(3, "systemctl status nginx", CommandBlockStatus::Succeeded),
        ]
    }

    #[test]
    fn custom_terminal_theme_rejects_invalid_hex_and_roundtrips() {
        assert_eq!(parse_terminal_hex_color("#0a1B2c"), Ok(0x0A1B2CFF));
        assert_eq!(terminal_color_hex_string(0x0A1B2CFF), "#0A1B2C");
        for invalid in ["#fff", "#1234567", "0A1B2C", "#GGGGGG", "#１２３４５６"] {
            assert!(parse_terminal_hex_color(invalid).is_err(), "{invalid}");
        }

        let mut ansi = [0; 16];
        for (index, color) in ansi.iter_mut().enumerate() {
            *color = ((index as u32 + 1) * 0x010203) << 8 | 0xFF;
        }
        let theme = TerminalCustomTheme {
            background: 0x010203FF,
            foreground: 0xF0F1F2FF,
            cursor: 0x445566FF,
            selection: 0x778899FF,
            ansi,
        };
        let encoded = theme.to_json_value();
        assert_eq!(
            TerminalCustomTheme::from_json_value(&encoded).expect("decode"),
            theme
        );

        let malformed = serde_json::json!({
            "background": "#010203",
            "foreground": "#F0F1F2",
            "cursor": "#445566",
            "selection": "#778899",
            "ansi": vec!["#000000"; 15]
        });
        assert!(TerminalCustomTheme::from_json_value(&malformed).is_err());
        let invalid_color = serde_json::json!({
            "background": "#010203",
            "foreground": "#F0F1",
            "cursor": "#445566",
            "selection": "#778899",
            "ansi": vec!["#000000"; 16]
        });
        assert!(TerminalCustomTheme::from_json_value(&invalid_color).is_err());
    }

    #[test]
    fn keyword_rules_validate_bounds_and_match_live_grid_spans() {
        let keywords =
            parse_terminal_keyword_lines(" Error \nerror\nwarning\n\n  failed ").expect("valid");
        assert_eq!(keywords, vec!["Error", "warning", "failed"]);
        assert!(parse_terminal_keyword_lines(&"x".repeat(65)).is_err());
        assert!(
            parse_terminal_keyword_lines(
                &(0..33)
                    .map(|index| format!("key{index}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
            .is_err(),
            "keyword count is bounded"
        );
        assert!(parse_terminal_keyword_lines("bad\u{0007}word").is_err());

        let mut emulator = TerminalEmulator::new(TerminalConfig {
            size: TerminalSize::new(24, 3).expect("size"),
            scrollback: 20,
        })
        .expect("emulator");
        emulator.feed(b"ERROR warning\r\nnormal failed\r\n");
        let snapshot = emulator.snapshot();
        let spans = find_terminal_keyword_spans(
            &snapshot,
            &[
                "error".to_owned(),
                "warning".to_owned(),
                "failed".to_owned(),
            ],
        );
        assert_eq!(
            spans,
            vec![
                TerminalKeywordSpan {
                    row: 0,
                    column: 0,
                    width: 5,
                },
                TerminalKeywordSpan {
                    row: 0,
                    column: 6,
                    width: 7,
                },
                TerminalKeywordSpan {
                    row: 1,
                    column: 7,
                    width: 6,
                },
            ]
        );

        let loaded = TerminalKeywordHighlights::from_json_value(&serde_json::json!({
            "color": "orange",
            "keywords": ["fatal", "fatal", "denied"]
        }))
        .expect("decode keywords");
        assert_eq!(loaded.color, "orange");
        assert_eq!(loaded.keywords, vec!["fatal", "denied"]);
    }

    #[test]
    fn fuzzy_suggestions_rank_initials_boundaries_subsequences_and_limit_results() {
        let blocks = vec![
            test_block(1, "git status", CommandBlockStatus::Succeeded),
            test_block(2, "git commit --amend", CommandBlockStatus::Failed),
            test_block(3, "docker compose up -d", CommandBlockStatus::Succeeded),
            test_block(4, "git status", CommandBlockStatus::Succeeded),
            test_block(
                5,
                "git stash push --include-untracked",
                CommandBlockStatus::Unknown,
            ),
        ];
        let initials = fuzzy_terminal_command_suggestions(&blocks, "dcu");
        assert_eq!(initials[0].command, "docker compose up -d");
        assert_eq!(initials[0].match_kind, TerminalCommandMatchKind::Initials);

        let exact = fuzzy_terminal_command_suggestions(&blocks, "status");
        assert_eq!(exact[0].command, "git status");
        assert_eq!(exact[0].match_kind, TerminalCommandMatchKind::Exact);
        assert_eq!(exact[0].block_id, 4, "newest duplicate wins");
        assert_eq!(
            exact
                .iter()
                .filter(|suggestion| suggestion.command == "git status")
                .count(),
            1
        );

        let boundary = fuzzy_terminal_command_suggestions(&blocks, "gca");
        assert_eq!(boundary[0].command, "git commit --amend");
        assert_eq!(boundary[0].match_kind, TerminalCommandMatchKind::Initials);

        let subsequence = fuzzy_terminal_command_suggestions(&blocks, "gcm");
        assert_eq!(subsequence[0].command, "git commit --amend");
        assert_eq!(
            subsequence[0].match_kind,
            TerminalCommandMatchKind::Subsequence
        );

        let mut many = Vec::new();
        for index in 0..12 {
            many.push(test_block(
                index + 10,
                &format!("git task-{index:02}"),
                CommandBlockStatus::Succeeded,
            ));
        }
        let limited = fuzzy_terminal_command_suggestions(&many, "git task");
        assert_eq!(limited.len(), 8, "suggestion result count is bounded");
        let mut truncated = test_block(99, "git hidden", CommandBlockStatus::Succeeded);
        truncated.command_truncated = true;
        assert!(fuzzy_terminal_command_suggestions(&[truncated], "git hidden").is_empty());
    }

    #[gpui_kit::test]
    fn custom_theme_and_keywords_preview_apply_persist_and_reset(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let temp = tempfile::tempdir().expect("tempdir");
        let paths = RuntimePaths::for_data_dir(temp.path());
        let runtime = NativeRuntime::open(paths.clone()).expect("runtime");
        let (view, cx) =
            cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

        cx.update(|window, app| {
            window.render_frame(app);
            view.update(app, |shell, cx| {
                shell.settings_open = true;
                shell.open_terminal_custom_theme_editor(window, cx);
            });
            window.render_frame(app);
            assert!(window.try_find("settings-terminal-custom-dialog").is_some());
            let fields = view
                .read(app)
                .terminal_layout
                .custom_theme_editor
                .as_ref()
                .expect("theme editor")
                .fields
                .clone();
            fields[0].update(app, |state, cx| {
                state.set_value("#12345", window, cx);
            });
            view.update(app, |shell, cx| {
                shell.preview_terminal_custom_theme(cx);
            });
            assert!(
                view.read(app)
                    .terminal_layout
                    .custom_theme_error
                    .as_deref()
                    .is_some_and(|error| error.contains("背景"))
            );
            assert_eq!(
                view.read(app).terminal_layout.theme,
                TerminalThemeChoice::Orbit
            );
            assert!(
                view.read(app)
                    .terminal_layout
                    .persisted_custom_theme
                    .is_none()
            );

            fields[0].update(app, |state, cx| {
                state.set_value("#010203", window, cx);
            });
            fields[1].update(app, |state, cx| {
                state.set_value("#F0F1F2", window, cx);
            });
            fields[5].update(app, |state, cx| {
                state.set_value("#AABBCC", window, cx);
            });
            view.update(app, |shell, cx| {
                shell.preview_terminal_custom_theme(cx);
                assert_eq!(shell.terminal_layout.theme, TerminalThemeChoice::Custom);
                assert!(shell.terminal_layout.custom_theme_preview);
                assert_eq!(
                    shell.terminal_layout.active_palette().background,
                    0x010203FF
                );
                assert_eq!(
                    shell.terminal_layout.persisted_theme,
                    TerminalThemeChoice::Orbit
                );
                assert!(shell.terminal_layout.persisted_custom_theme.is_none());
                shell.close_terminal_custom_theme_editor(window, cx);
                assert_eq!(
                    shell.terminal_layout.theme,
                    TerminalThemeChoice::Orbit,
                    "closing a preview restores saved palette"
                );
            });

            view.update(app, |shell, cx| {
                shell.open_terminal_custom_theme_editor(window, cx);
            });
            let fields = view
                .read(app)
                .terminal_layout
                .custom_theme_editor
                .as_ref()
                .expect("theme editor")
                .fields
                .clone();
            fields[0].update(app, |state, cx| {
                state.set_value("#010203", window, cx);
            });
            fields[1].update(app, |state, cx| {
                state.set_value("#F0F1F2", window, cx);
            });
            view.update(app, |shell, cx| {
                shell.apply_terminal_custom_theme(cx);
                assert_eq!(
                    shell.terminal_layout.persisted_theme,
                    TerminalThemeChoice::Custom
                );
                assert_eq!(
                    shell.terminal_layout.active_palette().background,
                    0x010203FF
                );
                shell.close_terminal_custom_theme_editor(window, cx);
                shell.open_terminal_keyword_editor(window, cx);
            });
            let keyword_input = view
                .read(app)
                .terminal_layout
                .keyword_editor
                .as_ref()
                .expect("keyword editor")
                .input
                .clone();
            keyword_input.update(app, |state, cx| {
                state.set_value("fatal\nDenied\nfatal", window, cx);
            });
            view.update(app, |shell, cx| {
                shell.set_terminal_keyword_color("red", cx);
                shell.apply_terminal_keywords(window, cx);
                assert_eq!(shell.terminal_layout.keyword_highlights.color, "red");
                assert_eq!(
                    shell.terminal_layout.keyword_highlights.keywords,
                    vec!["fatal", "Denied"]
                );
            });
            keyword_input.update(app, |state, cx| {
                state.set_value("x".repeat(65), window, cx);
            });
            view.update(app, |shell, cx| {
                shell.apply_terminal_keywords(window, cx);
                assert!(shell.terminal_layout.keyword_editor_error.is_some());
                assert_eq!(
                    shell.terminal_layout.keyword_highlights.keywords,
                    vec!["fatal", "Denied"],
                    "invalid keyword input is not persisted or applied"
                );
                shell.close_terminal_keyword_editor(window, cx);
            });
        });

        let reopened = NativeRuntime::open(paths.clone()).expect("reopen");
        let layout = load_terminal_layout(&reopened);
        assert_eq!(layout.theme, TerminalThemeChoice::Custom);
        assert_eq!(layout.custom_theme.expect("custom").background, 0x010203FF);
        assert_eq!(layout.keyword_highlights.color, "red");
        assert_eq!(layout.keyword_highlights.keywords, vec!["fatal", "Denied"]);

        cx.update(|_, app| {
            view.update(app, |shell, cx| {
                shell.set_terminal_theme(TerminalThemeChoice::Nord, cx);
                assert_eq!(shell.terminal_layout.theme, TerminalThemeChoice::Nord);
                assert!(shell.terminal_layout.persisted_custom_theme.is_some());
            });
        });
        let builtin = load_terminal_layout(&NativeRuntime::open(paths.clone()).expect("reopen"));
        assert_eq!(builtin.theme, TerminalThemeChoice::Nord);
        assert!(builtin.custom_theme.is_some());

        cx.update(|window, app| {
            view.update(app, |shell, cx| {
                shell.reset_terminal_custom_theme(window, cx);
                assert_eq!(shell.terminal_layout.theme, TerminalThemeChoice::Orbit);
                assert!(shell.terminal_layout.persisted_custom_theme.is_none());
            });
        });
        let reset = load_terminal_layout(&NativeRuntime::open(paths).expect("reopen"));
        assert_eq!(reset.theme, TerminalThemeChoice::Orbit);
        assert!(reset.custom_theme.is_none());
    }

    #[gpui_kit::test]
    fn command_drawer_fuzzy_suggestions_support_keyboard_fill_run_and_sensitive_pause(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
        cx.update(|window, app| {
            view.update(app, |shell, cx| {
                let mut emulator = TerminalEmulator::new(TerminalConfig {
                    size: TerminalSize::new(80, 12).expect("size"),
                    scrollback: 500,
                })
                .expect("emulator");
                emulator.feed(b"ERROR warning\r\n");
                let mut snapshot = emulator.snapshot();
                snapshot.command_blocks = suggestion_test_blocks();
                let focus = cx.focus_handle();
                shell.terminal_tabs.push(LiveTerminal {
                    id: 51,
                    node_id: "test-node".to_owned(),
                    node_name: "test-node".to_owned(),
                    endpoint: "ops@127.0.0.1:22".to_owned(),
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
                shell.active_terminal = Some(51);
                shell.model.select_section(AppSection::Terminal);
                cx.notify();
            });
            window.render_frame(app);
            assert!(window.try_find("terminal-keyword-highlight-0").is_some());
            window.click("terminal-command-drawer-toggle", app);
            window.render_frame(app);
            assert!(window.try_find("terminal-command-drawer").is_some());
            assert!(
                window
                    .try_find("terminal-command-suggestion-input")
                    .is_some()
            );

            window.input("git", app);
            window.render_frame(app);
            assert!(window.try_find("terminal-command-suggestion-1").is_some());
            assert!(window.try_find("terminal-command-suggestion-2").is_some());
            window.press("down", app);
            window.press("enter", app);
            window.render_frame(app);
            assert_eq!(
                view.read(app).terminal_tabs[0].pending_commands,
                vec!["git stash push --include-untracked\r".to_owned()]
            );

            window.click("terminal-history-pause", app);
            window.render_frame(app);
            assert!(
                window
                    .try_find("terminal-command-suggestions-hidden")
                    .is_some()
            );
            assert!(
                window
                    .try_find("terminal-command-suggestion-input")
                    .is_none()
            );
            assert!(window.try_find("terminal-command-suggestion-1").is_none());
            window.click("terminal-history-pause", app);
            window.render_frame(app);
            view.update(app, |shell, cx| {
                shell.terminal_tabs[0].snapshot.command_blocks = suggestion_test_blocks();
                cx.notify();
            });
            window.input("gsp", app);
            window.render_frame(app);
            window.press("ctrl-enter", app);
            window.render_frame(app);
            assert_eq!(
                view.read(app)
                    .terminal_layout
                    .command_suggestions
                    .get(&51)
                    .expect("suggestion ui")
                    .input
                    .read(app)
                    .value()
                    .as_ref(),
                "git stash push --include-untracked"
            );
            window.press("enter", app);
            window.render_frame(app);
            assert_eq!(
                view.read(app).terminal_tabs[0].pending_commands,
                vec![
                    "git stash push --include-untracked\r".to_owned(),
                    "git stash push --include-untracked\r".to_owned(),
                ]
            );
        });
    }
}

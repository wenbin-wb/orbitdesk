//! 桌面壳：内置应用注册表、Dock、外观偏好、通知中心与应用启动器。

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::Animation;

use super::shell::nav_label;
use super::*;

pub(super) const DESKTOP_PREFERENCES_KEY: &str = "ui.desktop";
const MAX_DESKTOP_NOTIFICATIONS: usize = 120;
const MAX_RECENT_DESKTOP_APPS: usize = 8;
const MAX_NOTIFICATION_SOURCE_CHARS: usize = 64;
const MAX_NOTIFICATION_SUMMARY_CHARS: usize = 160;
const NOTIFICATION_DEDUPE_WINDOW_MS: i64 = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum NotificationCategory {
    System,
    Sync,
    Terminal,
    Desktop,
}

impl NotificationCategory {
    pub(super) const ALL: [Self; 4] = [Self::System, Self::Sync, Self::Terminal, Self::Desktop];

    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Sync => "sync",
            Self::Terminal => "terminal",
            Self::Desktop => "desktop",
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::System => "系统",
            Self::Sync => "同步",
            Self::Terminal => "终端",
            Self::Desktop => "桌面",
        }
    }

    pub(super) const fn icon(self) -> IconName {
        match self {
            Self::System => IconName::Activity,
            Self::Sync => IconName::CloudSync,
            Self::Terminal => IconName::SquareTerminal,
            Self::Desktop => IconName::LayoutDashboard,
        }
    }

    pub(super) const fn section(self) -> AppSection {
        match self {
            Self::System => AppSection::System,
            Self::Sync => AppSection::Sync,
            Self::Terminal => AppSection::Terminal,
            Self::Desktop => AppSection::Fleet,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NotificationSeverity {
    Info,
    Success,
    Warning,
    Error,
}

impl NotificationSeverity {
    pub(super) const fn icon(self) -> IconName {
        match self {
            Self::Info => IconName::Info,
            Self::Success => IconName::CircleCheck,
            Self::Warning => IconName::TriangleAlert,
            Self::Error => IconName::CircleAlert,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DesktopNotification {
    pub(super) id: u64,
    pub(super) category: NotificationCategory,
    pub(super) severity: NotificationSeverity,
    pub(super) source: String,
    pub(super) summary: String,
    pub(super) created_at_ms: i64,
    pub(super) read: bool,
    pub(super) silenced: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NotificationPolicy {
    pub(super) do_not_disturb: bool,
    pub(super) system: bool,
    pub(super) sync: bool,
    pub(super) terminal: bool,
    pub(super) desktop: bool,
}

impl Default for NotificationPolicy {
    fn default() -> Self {
        Self {
            do_not_disturb: false,
            system: true,
            sync: true,
            terminal: true,
            desktop: true,
        }
    }
}

impl NotificationPolicy {
    pub(super) const fn allows(self, category: NotificationCategory) -> bool {
        match category {
            NotificationCategory::System => self.system,
            NotificationCategory::Sync => self.sync,
            NotificationCategory::Terminal => self.terminal,
            NotificationCategory::Desktop => self.desktop,
        }
    }

    pub(super) fn set_category(&mut self, category: NotificationCategory, enabled: bool) {
        match category {
            NotificationCategory::System => self.system = enabled,
            NotificationCategory::Sync => self.sync = enabled,
            NotificationCategory::Terminal => self.terminal = enabled,
            NotificationCategory::Desktop => self.desktop = enabled,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AppRegistryEntry {
    pub(super) section: AppSection,
    pub(super) pinned: bool,
    pub(super) hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AppRegistryState {
    pub(super) entries: Vec<AppRegistryEntry>,
    pub(super) recent: Vec<AppSection>,
}

impl Default for AppRegistryState {
    fn default() -> Self {
        Self {
            entries: AppSection::ALL
                .into_iter()
                .map(|section| AppRegistryEntry {
                    section,
                    pinned: default_dock_pinned(section),
                    hidden: false,
                })
                .collect(),
            recent: Vec::new(),
        }
    }
}

impl AppRegistryState {
    pub(super) fn visible_sections(&self) -> Vec<AppSection> {
        self.entries
            .iter()
            .filter(|entry| !entry.hidden)
            .map(|entry| entry.section)
            .collect()
    }

    pub(super) fn pinned_sections(&self) -> Vec<AppSection> {
        self.entries
            .iter()
            .filter(|entry| entry.pinned && !entry.hidden)
            .map(|entry| entry.section)
            .collect()
    }

    pub(super) fn first_visible_section(&self) -> Option<AppSection> {
        self.entries
            .iter()
            .find(|entry| !entry.hidden)
            .map(|entry| entry.section)
    }

    pub(super) fn entry(&self, section: AppSection) -> Option<&AppRegistryEntry> {
        self.entries.iter().find(|entry| entry.section == section)
    }

    pub(super) fn is_visible(&self, section: AppSection) -> bool {
        self.entry(section).is_some_and(|entry| !entry.hidden)
    }

    pub(super) fn is_pinned(&self, section: AppSection) -> bool {
        self.entry(section)
            .is_some_and(|entry| entry.pinned && !entry.hidden)
    }

    pub(super) fn is_recent(&self, section: AppSection) -> bool {
        self.recent.contains(&section)
    }

    pub(super) fn record_recent(&mut self, section: AppSection) -> bool {
        if self.recent.first() == Some(&section) {
            return false;
        }
        self.recent.retain(|existing| *existing != section);
        self.recent.insert(0, section);
        self.recent.truncate(MAX_RECENT_DESKTOP_APPS);
        true
    }

    pub(super) fn toggle_pinned(&mut self, section: AppSection) -> bool {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.section == section)
        else {
            return false;
        };
        entry.pinned = !entry.pinned;
        true
    }

    pub(super) fn set_hidden(
        &mut self,
        section: AppSection,
        hidden: bool,
    ) -> Result<bool, &'static str> {
        let visible_count = self.entries.iter().filter(|entry| !entry.hidden).count();
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.section == section)
        else {
            return Ok(false);
        };
        if entry.hidden == hidden {
            return Ok(false);
        }
        if hidden && visible_count <= 1 {
            return Err("至少需要保留一个可见应用");
        }
        entry.hidden = hidden;
        Ok(true)
    }

    pub(super) fn move_entry(&mut self, section: AppSection, delta: i32) -> bool {
        let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.section == section)
        else {
            return false;
        };
        let target = if delta < 0 {
            index.checked_sub(1)
        } else {
            Some(index + 1).filter(|target| *target < self.entries.len())
        };
        let Some(target) = target else {
            return false;
        };
        self.entries.swap(index, target);
        true
    }

    fn normalize(&mut self) {
        let mut entries = self
            .entries
            .drain(..)
            .filter(|entry| AppSection::ALL.contains(&entry.section))
            .collect::<Vec<_>>();
        if entries.is_empty() {
            *self = Self::default();
            return;
        }
        if entries.iter().all(|entry| entry.hidden) {
            entries[0].hidden = false;
        }
        self.entries = entries;
        let mut seen = HashSet::new();
        self.recent
            .retain(|section| AppSection::ALL.contains(section) && seen.insert(*section));
        self.recent.truncate(MAX_RECENT_DESKTOP_APPS);
    }
}

fn default_dock_pinned(section: AppSection) -> bool {
    matches!(
        section,
        AppSection::Fleet
            | AppSection::Terminal
            | AppSection::Files
            | AppSection::Notes
            | AppSection::System
            | AppSection::Ai
            | AppSection::Sync
            | AppSection::Apps
    )
}

pub(super) struct AppLauncher {
    pub(super) input: Entity<InputState>,
    _subscription: Subscription,
    previous_focus: Option<FocusHandle>,
    pub(super) selected: usize,
}

pub(super) struct DesktopState {
    pub(super) apps: AppRegistryState,
    pub(super) appearance: theme::AppearanceSettings,
    pub(super) notification_policy: NotificationPolicy,
    pub(super) notifications: VecDeque<DesktopNotification>,
    pub(super) next_notification_id: u64,
    pub(super) notification_filter: Option<NotificationCategory>,
    pub(super) apps_dialog_open: bool,
    pub(super) apps_dialog_error: Option<String>,
    pub(super) desktop_settings_expanded: bool,
    pub(super) notification_center_open: bool,
    pub(super) shortcut_help_open: bool,
    pub(super) launcher: Option<AppLauncher>,
    overlay_focus: Option<FocusHandle>,
    overlay_previous_focus: Option<FocusHandle>,
    last_terminal_notification_id: Option<u64>,
    last_sync_notice: Option<String>,
    last_sync_error: Option<String>,
    last_system_signature: Option<String>,
}

impl Default for DesktopState {
    fn default() -> Self {
        Self {
            apps: AppRegistryState::default(),
            appearance: theme::AppearanceSettings::default(),
            notification_policy: NotificationPolicy::default(),
            notifications: VecDeque::new(),
            next_notification_id: 1,
            notification_filter: None,
            apps_dialog_open: false,
            apps_dialog_error: None,
            desktop_settings_expanded: false,
            notification_center_open: false,
            shortcut_help_open: false,
            launcher: None,
            overlay_focus: None,
            overlay_previous_focus: None,
            last_terminal_notification_id: None,
            last_sync_notice: None,
            last_sync_error: None,
            last_system_signature: None,
        }
    }
}

impl DesktopState {
    pub(super) fn preview() -> Self {
        let mut state = Self::default();
        let now = current_time_ms();
        state.seed_preview_notifications(now);
        if let Ok(mode) = std::env::var("ORBITDESK_PREVIEW_APPEARANCE")
            && let Some(mode) = theme::AppearanceMode::parse(&mode)
        {
            state.appearance.mode = mode;
        }
        if std::env::var("ORBITDESK_PREVIEW_HIGH_CONTRAST").is_ok_and(|value| value == "1") {
            state.appearance.high_contrast = true;
        }
        if std::env::var("ORBITDESK_PREVIEW_REDUCED_MOTION").is_ok_and(|value| value == "1") {
            state.appearance.reduced_motion = true;
        }
        if let Ok(density) = std::env::var("ORBITDESK_PREVIEW_DENSITY")
            && let Some(density) = theme::UiDensity::parse(&density)
        {
            state.appearance.density = density;
        }
        if std::env::var("ORBITDESK_PREVIEW_DND").is_ok_and(|value| value == "1") {
            state.notification_policy.do_not_disturb = true;
        }
        if std::env::var("ORBITDESK_PREVIEW_APPS").is_ok_and(|value| value == "1") {
            state.apps_dialog_open = true;
        }
        if std::env::var("ORBITDESK_PREVIEW_NOTIFICATIONS").is_ok_and(|value| value == "1") {
            state.notification_center_open = true;
        }
        if std::env::var("ORBITDESK_PREVIEW_SHORTCUTS").is_ok_and(|value| value == "1") {
            state.shortcut_help_open = true;
        }
        state
    }

    fn seed_preview_notifications(&mut self, now: i64) {
        self.notifications.push_back(DesktopNotification {
            id: 1,
            category: NotificationCategory::System,
            severity: NotificationSeverity::Warning,
            source: "gpu-lab-03".to_owned(),
            summary: "系统盘点完成：2 项服务、1 个失败单元，建议检查 docker.service".to_owned(),
            created_at_ms: now - 420_000,
            read: false,
            silenced: false,
        });
        self.notifications.push_back(DesktopNotification {
            id: 2,
            category: NotificationCategory::Sync,
            severity: NotificationSeverity::Success,
            source: "团队 WebDAV".to_owned(),
            summary: "加密同步完成：已拉取 3 条记录并推送 2 条本地记录".to_owned(),
            created_at_ms: now - 180_000,
            read: false,
            silenced: false,
        });
        self.notifications.push_back(DesktopNotification {
            id: 3,
            category: NotificationCategory::Terminal,
            severity: NotificationSeverity::Info,
            source: "终端 · edge-gateway-01".to_owned(),
            summary: "输出触发器已命中：磁盘空间告警".to_owned(),
            created_at_ms: now - 65_000,
            read: true,
            silenced: false,
        });
        self.next_notification_id = 4;
    }

    pub(super) fn from_preferences(value: Option<&serde_json::Value>, preview: bool) -> Self {
        let mut state = if preview {
            Self::preview()
        } else {
            Self::default()
        };
        let Some(root) = value.and_then(serde_json::Value::as_object) else {
            return state;
        };
        if let Some(apps) = root.get("apps") {
            state.apps = parse_app_registry(apps);
        }
        state.apps.normalize();
        if let Some(value) = root.get("recent") {
            state.apps.recent = parse_recent_apps(value);
            state.apps.normalize();
        }
        if let Some(appearance) = root
            .get("appearance")
            .and_then(serde_json::Value::as_object)
        {
            if let Some(mode) = appearance
                .get("mode")
                .and_then(serde_json::Value::as_str)
                .and_then(theme::AppearanceMode::parse)
            {
                state.appearance.mode = mode;
            }
            if let Some(value) = appearance
                .get("highContrast")
                .and_then(serde_json::Value::as_bool)
            {
                state.appearance.high_contrast = value;
            }
            if let Some(value) = appearance
                .get("reducedMotion")
                .and_then(serde_json::Value::as_bool)
            {
                state.appearance.reduced_motion = value;
            }
            if let Some(density) = appearance
                .get("density")
                .and_then(serde_json::Value::as_str)
                .and_then(theme::UiDensity::parse)
            {
                state.appearance.density = density;
            }
        }
        if let Some(notifications) = root
            .get("notifications")
            .and_then(serde_json::Value::as_object)
        {
            if let Some(value) = notifications
                .get("doNotDisturb")
                .and_then(serde_json::Value::as_bool)
            {
                state.notification_policy.do_not_disturb = value;
            }
            if let Some(categories) = notifications
                .get("categories")
                .and_then(serde_json::Value::as_object)
            {
                for category in NotificationCategory::ALL {
                    if let Some(value) = categories
                        .get(category.id())
                        .and_then(serde_json::Value::as_bool)
                    {
                        state.notification_policy.set_category(category, value);
                    }
                }
            }
        }
        state
    }

    pub(super) fn to_preferences(&self) -> serde_json::Value {
        serde_json::json!({
            "schemaVersion": 1,
            "apps": self.apps.entries.iter().map(|entry| {
                serde_json::json!({
                    "id": entry.section.id(),
                    "pinned": entry.pinned,
                    "hidden": entry.hidden,
                })
            }).collect::<Vec<_>>(),
            "recent": self.apps.recent.iter().map(|section| section.id()).collect::<Vec<_>>(),
            "appearance": {
                "mode": self.appearance.mode.id(),
                "highContrast": self.appearance.high_contrast,
                "reducedMotion": self.appearance.reduced_motion,
                "density": self.appearance.density.id(),
            },
            "notifications": {
                "doNotDisturb": self.notification_policy.do_not_disturb,
                "categories": {
                    "system": self.notification_policy.system,
                    "sync": self.notification_policy.sync,
                    "terminal": self.notification_policy.terminal,
                    "desktop": self.notification_policy.desktop,
                },
            },
        })
    }

    pub(super) fn unread_notification_count(&self) -> usize {
        self.notifications
            .iter()
            .filter(|notification| !notification.read && !notification.silenced)
            .count()
    }

    fn push_notification(
        &mut self,
        category: NotificationCategory,
        severity: NotificationSeverity,
        source: &str,
        summary: &str,
    ) -> bool {
        if !self.notification_policy.allows(category) {
            return false;
        }
        let source = sanitize_notification_text(source, MAX_NOTIFICATION_SOURCE_CHARS);
        let summary = sanitize_notification_text(summary, MAX_NOTIFICATION_SUMMARY_CHARS);
        if summary.is_empty() {
            return false;
        }
        let now = current_time_ms();
        if let Some(last) = self.notifications.back()
            && last.category == category
            && last.source == source
            && last.summary == summary
            && now.saturating_sub(last.created_at_ms) < NOTIFICATION_DEDUPE_WINDOW_MS
        {
            return false;
        }
        let silenced = self.notification_policy.do_not_disturb;
        let id = self.next_notification_id;
        self.next_notification_id = self.next_notification_id.wrapping_add(1).max(1);
        while self.notifications.len() >= MAX_DESKTOP_NOTIFICATIONS {
            self.notifications.pop_front();
        }
        self.notifications.push_back(DesktopNotification {
            id,
            category,
            severity,
            source,
            summary,
            created_at_ms: now,
            read: silenced,
            silenced,
        });
        true
    }

    fn mark_notification_read(&mut self, id: u64) -> bool {
        let Some(notification) = self
            .notifications
            .iter_mut()
            .find(|notification| notification.id == id)
        else {
            return false;
        };
        if notification.read {
            return false;
        }
        notification.read = true;
        true
    }

    fn mark_all_notifications_read(&mut self) -> bool {
        let mut changed = false;
        for notification in &mut self.notifications {
            if !notification.read {
                notification.read = true;
                changed = true;
            }
        }
        changed
    }

    fn clear_notifications(&mut self) {
        self.notifications.clear();
    }

    fn filtered_notifications(&self) -> Vec<&DesktopNotification> {
        self.notifications
            .iter()
            .filter(|notification| {
                self.notification_filter
                    .is_none_or(|filter| filter == notification.category)
            })
            .collect()
    }
}

fn parse_app_registry(value: &serde_json::Value) -> AppRegistryState {
    let defaults = AppRegistryState::default();
    let mut entries: Vec<AppRegistryEntry> = Vec::new();
    let mut seen = HashSet::new();
    if let Some(items) = value.as_array() {
        for item in items {
            let Some(item) = item.as_object() else {
                continue;
            };
            let Some(section) = item
                .get("id")
                .and_then(serde_json::Value::as_str)
                .and_then(AppSection::from_id)
            else {
                continue;
            };
            let default = defaults
                .entry(section)
                .expect("default registry contains every app section");
            let parsed = AppRegistryEntry {
                section,
                pinned: item
                    .get("pinned")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(default.pinned),
                hidden: item
                    .get("hidden")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(default.hidden),
            };
            if let Some(existing) = entries.iter_mut().find(|entry| entry.section == section) {
                *existing = parsed;
            } else {
                seen.insert(section);
                entries.push(parsed);
            }
        }
    }
    for default in &defaults.entries {
        if seen.insert(default.section) {
            entries.push(default.clone());
        }
    }
    AppRegistryState {
        entries,
        recent: Vec::new(),
    }
}

fn parse_recent_apps(value: &serde_json::Value) -> Vec<AppSection> {
    let mut recent = Vec::new();
    let Some(items) = value.as_array() else {
        return recent;
    };
    for item in items {
        let Some(section) = item.as_str().and_then(AppSection::from_id) else {
            continue;
        };
        if !recent.contains(&section) {
            recent.push(section);
        }
        if recent.len() >= MAX_RECENT_DESKTOP_APPS {
            break;
        }
    }
    recent
}

pub(super) fn load_desktop_state(runtime: &NativeRuntime) -> DesktopState {
    let stored = runtime
        .settings_blocking()
        .ok()
        .and_then(|settings| settings.extra.get(DESKTOP_PREFERENCES_KEY).cloned());
    DesktopState::from_preferences(stored.as_ref(), false)
}

pub(super) fn sanitize_notification_text(raw: &str, max_chars: usize) -> String {
    let normalized = raw
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect::<String>();
    if normalized.to_ascii_lowercase().contains("private key") {
        return "[已脱敏]".to_owned();
    }
    let mut redact_remaining = 0_u8;
    let mut output = Vec::new();
    for word in normalized.split_whitespace() {
        let lower = word.to_ascii_lowercase();
        if redact_remaining > 0 {
            output.push("[已脱敏]".to_owned());
            redact_remaining -= 1;
            continue;
        }
        let trimmed = lower.trim_matches(|c: char| !c.is_ascii_alphabetic());
        if trimmed == "authorization" {
            output.push("[已脱敏]".to_owned());
            redact_remaining = 2;
            continue;
        }
        if trimmed == "bearer" {
            output.push("[已脱敏]".to_owned());
            redact_remaining = 1;
            continue;
        }
        if matches!(
            trimmed,
            "password" | "passwd" | "token" | "secret" | "api_key" | "apikey"
        ) {
            output.push("[已脱敏]".to_owned());
            redact_remaining = 1;
            continue;
        }
        if contains_secret_key(&lower) {
            output.push("[已脱敏]".to_owned());
            continue;
        }
        if let Some(sanitized) = sanitize_url_userinfo(word) {
            output.push(sanitized);
            continue;
        }
        output.push(word.to_owned());
    }
    let compact = output.join(" ");
    let mut result = compact.chars().take(max_chars).collect::<String>();
    if compact.chars().count() > max_chars {
        result.push('…');
    }
    result
}

fn contains_secret_key(word: &str) -> bool {
    const MARKERS: [&str; 10] = [
        "password", "passwd", "token=", "token:", "secret=", "secret:", "auth=", "sig=", "api_key",
        "apikey",
    ];
    MARKERS.iter().any(|marker| word.contains(marker))
        || word.starts_with("authorization:")
        || word.starts_with("cookie:")
        || word.starts_with("set-cookie:")
}

fn sanitize_url_userinfo(word: &str) -> Option<String> {
    let scheme = word.find("://")?;
    let authority_start = scheme + 3;
    let remainder = &word[authority_start..];
    let authority_end = remainder.find('/').unwrap_or(remainder.len());
    let authority = &remainder[..authority_end];
    let at = authority.rfind('@')?;
    Some(format!(
        "{}[已脱敏]{}",
        &word[..authority_start],
        &remainder[at + 1..]
    ))
}

fn current_time_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}

impl OrbitShell {
    pub(super) fn persist_desktop_preferences(&self) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let value = self.desktop.to_preferences();
        let _ = runtime.update_settings_blocking(move |settings| {
            settings
                .extra
                .insert(DESKTOP_PREFERENCES_KEY.to_owned(), value);
        });
    }

    pub(super) fn apply_loaded_desktop_appearance(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        theme::apply_settings(cx, Some(window), &self.desktop.appearance);
    }

    pub(super) fn record_desktop_recent(&mut self, section: AppSection) {
        if self.desktop.apps.record_recent(section) {
            self.persist_desktop_preferences();
        }
    }

    pub(super) fn set_appearance_mode(
        &mut self,
        mode: theme::AppearanceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.desktop.appearance.mode = mode;
        self.persist_desktop_preferences();
        theme::apply_settings(cx, Some(window), &self.desktop.appearance);
        cx.notify();
    }

    pub(super) fn set_high_contrast(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.desktop.appearance.high_contrast = enabled;
        self.persist_desktop_preferences();
        theme::apply_settings(cx, Some(window), &self.desktop.appearance);
        cx.notify();
    }

    pub(super) fn set_reduced_motion(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.desktop.appearance.reduced_motion = enabled;
        self.persist_desktop_preferences();
        theme::apply_settings(cx, Some(window), &self.desktop.appearance);
        cx.notify();
    }

    pub(super) fn set_ui_density(
        &mut self,
        density: theme::UiDensity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.desktop.appearance.density = density;
        self.persist_desktop_preferences();
        theme::apply_settings(cx, Some(window), &self.desktop.appearance);
        self.sync_terminal_sizes(window, cx);
        cx.notify();
    }

    pub(super) fn toggle_notification_dnd(&mut self, cx: &mut Context<Self>) {
        self.desktop.notification_policy.do_not_disturb =
            !self.desktop.notification_policy.do_not_disturb;
        self.persist_desktop_preferences();
        cx.notify();
    }

    pub(super) fn set_notification_category(
        &mut self,
        category: NotificationCategory,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.desktop
            .notification_policy
            .set_category(category, enabled);
        self.persist_desktop_preferences();
        cx.notify();
    }

    pub(super) fn open_desktop_apps(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.desktop.apps_dialog_open {
            self.close_desktop_apps(window, cx);
            return;
        }
        if self.command_palette.is_some() {
            self.close_command_palette(window, cx);
        }
        if self.desktop.launcher.is_some() {
            self.close_app_launcher(window, cx);
        }
        if self.desktop.notification_center_open {
            self.close_notification_center(window, cx);
        }
        if self.desktop.shortcut_help_open {
            self.close_shortcut_help(window, cx);
        }
        self.desktop.apps_dialog_open = true;
        self.desktop.apps_dialog_error = None;
        self.focus_desktop_overlay(window, cx);
        cx.notify();
    }

    pub(super) fn close_desktop_apps(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.desktop.apps_dialog_open = false;
        self.desktop.apps_dialog_error = None;
        self.restore_desktop_overlay_focus(window, cx);
        cx.notify();
    }

    pub(super) fn toggle_desktop_app_pin(&mut self, section: AppSection, cx: &mut Context<Self>) {
        if self.desktop.apps.toggle_pinned(section) {
            self.desktop.apps_dialog_error = None;
            self.persist_desktop_preferences();
            cx.notify();
        }
    }

    pub(super) fn move_desktop_app(
        &mut self,
        section: AppSection,
        delta: i32,
        cx: &mut Context<Self>,
    ) {
        if self.desktop.apps.move_entry(section, delta) {
            self.desktop.apps_dialog_error = None;
            self.persist_desktop_preferences();
            cx.notify();
        }
    }

    pub(super) fn toggle_desktop_app_hidden(
        &mut self,
        section: AppSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let currently_hidden = self
            .desktop
            .apps
            .entry(section)
            .is_some_and(|entry| entry.hidden);
        match self.desktop.apps.set_hidden(section, !currently_hidden) {
            Ok(false) => {}
            Ok(true) => {
                self.desktop.apps_dialog_error = None;
                if !currently_hidden
                    && self.model.active_section == section
                    && let Some(next) = self.desktop.apps.first_visible_section()
                {
                    self.enter_section(next, window, cx);
                }
                self.persist_desktop_preferences();
                cx.notify();
            }
            Err(error) => {
                self.desktop.apps_dialog_error = Some(error.to_owned());
                cx.notify();
            }
        }
    }

    pub(super) fn reset_desktop_apps(&mut self, cx: &mut Context<Self>) {
        self.desktop.apps = AppRegistryState::default();
        self.desktop.apps_dialog_error = None;
        self.persist_desktop_preferences();
        cx.notify();
    }

    pub(super) fn open_desktop_app(
        &mut self,
        section: AppSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.desktop.apps.is_visible(section) {
            self.desktop.apps_dialog_error = Some("请先恢复该应用的显示，再打开".to_owned());
            cx.notify();
            return;
        }
        self.desktop.apps_dialog_open = false;
        self.restore_desktop_overlay_focus(window, cx);
        self.enter_section(section, window, cx);
    }

    pub(super) fn open_app_launcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.desktop.launcher.is_some() {
            self.close_app_launcher(window, cx);
            return;
        }
        if self.node_editor.is_some() || self.delete_confirm.is_some() {
            return;
        }
        if self.command_palette.is_some() {
            self.close_command_palette(window, cx);
        }
        if self.desktop.apps_dialog_open {
            self.close_desktop_apps(window, cx);
        }
        if self.desktop.notification_center_open {
            self.close_notification_center(window, cx);
        }
        if self.desktop.shortcut_help_open {
            self.close_shortcut_help(window, cx);
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索应用、页面或工具…"));
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(launcher) = this.desktop.launcher.as_mut()
            {
                launcher.selected = 0;
            }
            cx.notify();
        });
        let previous_focus = window.focused(cx);
        self.desktop.launcher = Some(AppLauncher {
            input: input.clone(),
            _subscription: subscription,
            previous_focus,
            selected: 0,
        });
        input.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(super) fn close_app_launcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(launcher) = self.desktop.launcher.take()
            && let Some(focus) = launcher.previous_focus
        {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn launcher_entries(&self, query: &str) -> Vec<AppSection> {
        let needle = query.trim().to_lowercase();
        self.desktop
            .apps
            .visible_sections()
            .into_iter()
            .filter(|section| {
                needle.is_empty()
                    || section.label().to_lowercase().contains(&needle)
                    || section.description().to_lowercase().contains(&needle)
                    || section.id().contains(&needle)
                    || nav_label(*section).to_lowercase().contains(&needle)
            })
            .collect()
    }

    pub(super) fn move_app_launcher_selection(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(launcher) = self.desktop.launcher.as_ref() else {
            return;
        };
        let query = launcher.input.read(cx).value().to_string();
        let current = launcher.selected;
        let entries = self.launcher_entries(&query);
        if entries.is_empty() {
            return;
        }
        let last = entries.len() - 1;
        let next = if delta > 0 {
            if current >= last { 0 } else { current + 1 }
        } else if current == 0 {
            last
        } else {
            current - 1
        };
        if let Some(launcher) = self.desktop.launcher.as_mut() {
            launcher.selected = next;
        }
        cx.notify();
    }

    pub(super) fn confirm_app_launcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(launcher) = self.desktop.launcher.as_ref() else {
            return;
        };
        let query = launcher.input.read(cx).value().to_string();
        let selected = launcher.selected;
        let entries = self.launcher_entries(&query);
        let Some(section) = entries.get(selected.min(entries.len().saturating_sub(1))) else {
            return;
        };
        let section = *section;
        self.close_app_launcher(window, cx);
        self.enter_section(section, window, cx);
    }

    pub(super) fn open_shortcut_help_from_launcher(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_app_launcher(window, cx);
        self.open_shortcut_help_focused(window, cx);
    }

    pub(super) fn open_desktop_apps_from_launcher(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_app_launcher(window, cx);
        self.open_desktop_apps(window, cx);
    }

    pub(super) fn open_shortcut_help(&mut self, cx: &mut Context<Self>) {
        self.desktop.apps_dialog_open = false;
        self.desktop.notification_center_open = false;
        self.desktop.shortcut_help_open = true;
        cx.notify();
    }

    pub(super) fn open_shortcut_help_focused(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.desktop.shortcut_help_open {
            self.close_shortcut_help(window, cx);
            return;
        }
        if self.desktop.apps_dialog_open {
            self.close_desktop_apps(window, cx);
        }
        if self.desktop.notification_center_open {
            self.close_notification_center(window, cx);
        }
        self.open_shortcut_help(cx);
        self.focus_desktop_overlay(window, cx);
        cx.notify();
    }

    pub(super) fn close_shortcut_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.desktop.shortcut_help_open = false;
        self.restore_desktop_overlay_focus(window, cx);
        cx.notify();
    }

    pub(super) fn open_notification_center(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.desktop.notification_center_open {
            self.close_notification_center(window, cx);
            return;
        }
        if self.command_palette.is_some() {
            self.close_command_palette(window, cx);
        }
        if self.desktop.launcher.is_some() {
            self.close_app_launcher(window, cx);
        }
        if self.desktop.apps_dialog_open {
            self.close_desktop_apps(window, cx);
        }
        if self.desktop.shortcut_help_open {
            self.close_shortcut_help(window, cx);
        }
        self.desktop.notification_center_open = true;
        self.focus_desktop_overlay(window, cx);
        cx.notify();
    }

    pub(super) fn close_notification_center(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.desktop.notification_center_open = false;
        self.restore_desktop_overlay_focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_desktop_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.desktop.launcher.is_some() {
            self.close_app_launcher(window, cx);
        } else if self.desktop.apps_dialog_open {
            self.close_desktop_apps(window, cx);
        } else if self.desktop.notification_center_open {
            self.close_notification_center(window, cx);
        } else if self.desktop.shortcut_help_open {
            self.close_shortcut_help(window, cx);
        }
    }

    pub(super) fn set_notification_filter(
        &mut self,
        filter: Option<NotificationCategory>,
        cx: &mut Context<Self>,
    ) {
        self.desktop.notification_filter = filter;
        cx.notify();
    }

    pub(super) fn mark_desktop_notification_read(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.desktop.mark_notification_read(id) {
            cx.notify();
        }
    }

    pub(super) fn mark_all_desktop_notifications_read(&mut self, cx: &mut Context<Self>) {
        if self.desktop.mark_all_notifications_read() {
            cx.notify();
        }
    }

    pub(super) fn clear_desktop_notifications(&mut self, cx: &mut Context<Self>) {
        self.desktop.clear_notifications();
        self.desktop.notification_filter = None;
        cx.notify();
    }

    pub(super) fn open_desktop_notification_target(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(category) = self
            .desktop
            .notifications
            .iter()
            .find(|notification| notification.id == id)
            .map(|notification| notification.category)
        else {
            return;
        };
        self.desktop.mark_notification_read(id);
        self.desktop.notification_center_open = false;
        self.restore_desktop_overlay_focus(window, cx);
        self.enter_section(category.section(), window, cx);
    }

    fn focus_desktop_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous = window.focused(cx).or_else(|| self.shell_focus.clone());
        let focus = cx.focus_handle();
        self.desktop.overlay_previous_focus = previous;
        self.desktop.overlay_focus = Some(focus.clone());
        window.focus(&focus, cx);
    }

    fn restore_desktop_overlay_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.desktop.overlay_focus = None;
        let previous = self
            .desktop
            .overlay_previous_focus
            .take()
            .or_else(|| self.shell_focus.clone());
        if let Some(previous) = previous {
            window.focus(&previous, cx);
        }
    }

    pub(super) fn observe_desktop_events(&mut self) {
        let terminal_id = self
            .terminal_triggers
            .latest_notification
            .as_ref()
            .map(|notice| notice.id);
        if terminal_id != self.desktop.last_terminal_notification_id {
            if let Some(notice) = self.terminal_triggers.latest_notification.clone() {
                let summary = format!(
                    "输出触发器已命中：{}（{}）",
                    notice.rule_name, notice.session_label
                );
                self.desktop.push_notification(
                    NotificationCategory::Terminal,
                    NotificationSeverity::Info,
                    &format!("终端 · {}", notice.session_label),
                    &summary,
                );
            }
            self.desktop.last_terminal_notification_id = terminal_id;
        }

        let sync_notice = self.sync_workbench.notice.clone();
        if sync_notice != self.desktop.last_sync_notice {
            if let Some(notice) = sync_notice.as_deref() {
                self.desktop.push_notification(
                    NotificationCategory::Sync,
                    NotificationSeverity::Success,
                    "云同步与备份",
                    notice,
                );
            }
            self.desktop.last_sync_notice = sync_notice;
        }
        let sync_error = self.sync_workbench.error.clone();
        if sync_error != self.desktop.last_sync_error {
            if let Some(error) = sync_error.as_deref() {
                self.desktop.push_notification(
                    NotificationCategory::Sync,
                    NotificationSeverity::Error,
                    "云同步与备份",
                    error,
                );
            }
            self.desktop.last_sync_error = sync_error;
        }

        let completed_system = self
            .system_state
            .as_ref()
            .filter(|state| !state.loading)
            .and_then(|state| {
                if let Some(inventory) = state.inventory.as_ref() {
                    let hostname = if inventory.hostname.trim().is_empty() {
                        state.node_name.clone()
                    } else {
                        inventory.hostname.clone()
                    };
                    let signature = format!(
                        "{}:{}:{}:{}:{}",
                        state.node_id,
                        hostname,
                        inventory.services.len(),
                        inventory.failed_units.len(),
                        inventory.containers.len()
                    );
                    Some((
                        signature,
                        state.node_name.clone(),
                        inventory.failed_units.len(),
                        inventory.services.len(),
                        inventory.containers.len(),
                    ))
                } else {
                    state.error.as_ref().map(|error| {
                        (
                            format!("{}:error:{error}", state.node_id),
                            state.node_name.clone(),
                            0,
                            0,
                            0,
                        )
                    })
                }
            });
        if let Some((signature, node_name, failed, services, containers)) = completed_system
            && self.desktop.last_system_signature.as_deref() != Some(signature.as_str())
        {
            let is_error = signature.contains(":error:");
            let severity = if is_error {
                NotificationSeverity::Error
            } else if failed > 0 {
                NotificationSeverity::Warning
            } else {
                NotificationSeverity::Success
            };
            let summary = if is_error {
                format!("系统盘点失败：{node_name}；请检查节点连接与服务权限")
            } else {
                format!(
                    "系统盘点完成：{node_name} · {services} 项服务 · {failed} 个失败单元 · {containers} 个容器"
                )
            };
            self.desktop.push_notification(
                NotificationCategory::System,
                severity,
                &node_name,
                &summary,
            );
            self.desktop.last_system_signature = Some(signature);
        }
    }
}

fn notification_tone(severity: NotificationSeverity) -> Hsla {
    match severity {
        NotificationSeverity::Info => theme::blue(),
        NotificationSeverity::Success => theme::success(),
        NotificationSeverity::Warning => theme::warning(),
        NotificationSeverity::Error => theme::danger(),
    }
}

fn format_relative_time(timestamp_ms: i64, now_ms: i64) -> String {
    let elapsed = now_ms.saturating_sub(timestamp_ms).max(0);
    if elapsed < 60_000 {
        return "刚刚".to_owned();
    }
    if elapsed < 3_600_000 {
        return format!("{} 分钟前", elapsed / 60_000);
    }
    if elapsed < 86_400_000 {
        return format!("{} 小时前", elapsed / 3_600_000);
    }
    format!("{} 天前", elapsed / 86_400_000)
}

fn desktop_tool_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    active: bool,
) -> Stateful<Div> {
    v_flex()
        .id(id)
        .w(px(58.))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(2.))
        .rounded(px(10.))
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
        .child(
            div()
                .text_size(px(9.5))
                .text_color(if active {
                    theme::text_strong()
                } else {
                    theme::text_faint()
                })
                .child(label),
        )
}

impl OrbitShell {
    pub(super) fn desktop_dock(&self, cx: &mut Context<Self>) -> AnyElement {
        let dock_height = theme::density_value(58., 66.);
        let pinned = self.desktop.apps.pinned_sections();
        let unread = self.desktop.unread_notification_count();
        let dnd = self.desktop.notification_policy.do_not_disturb;

        let app_buttons = pinned
            .into_iter()
            .map(|section| {
                let active = self.model.active_section == section;
                div()
                    .id(format!("dock-app-{}", section.id()))
                    .relative()
                    .w(px(58.))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .rounded(px(10.))
                    .when(active, |this| this.bg(theme::surface_hover()))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::surface_raised()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.enter_section(section, window, cx);
                    }))
                    .when(active, |this| {
                        this.child(
                            div()
                                .absolute()
                                .top(px(3.))
                                .w(px(16.))
                                .h(px(2.))
                                .rounded(px(999.))
                                .bg(theme::text_strong()),
                        )
                    })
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
                            .w(px(52.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_center()
                            .text_size(px(9.5))
                            .text_color(if active {
                                theme::text_strong()
                            } else {
                                theme::text_faint()
                            })
                            .child(nav_label(section)),
                    )
                    .test_support()
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        let badge = if unread > 0 {
            let label = if unread > 99 {
                "99+".to_owned()
            } else {
                unread.to_string()
            };
            let pill = div()
                .id("desktop-notification-badge")
                .absolute()
                .top(px(4.))
                .right(px(10.))
                .min_w(px(17.))
                .h(px(17.))
                .px(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(999.))
                .bg(theme::danger())
                .text_size(px(9.))
                .font_semibold()
                .text_color(if theme::is_dark() {
                    theme::hex(0x11151BFF)
                } else {
                    theme::hex(0xFFFFFFFF)
                })
                .child(label)
                .test_support();
            if theme::motion_enabled() && !dnd {
                pill.with_animation(
                    "desktop-notification-pulse",
                    Animation::new(Duration::from_millis(1_500)).repeat(),
                    |element, progress| element.opacity(0.72 + 0.28 * progress),
                )
                .into_any_element()
            } else {
                pill.into_any_element()
            }
        } else {
            div().into_any_element()
        };

        h_flex()
            .id("desktop-dock")
            .relative()
            .flex_shrink_0()
            .w_full()
            .h(px(dock_height))
            .items_center()
            .justify_center()
            .gap(px(4.))
            .px(px(12.))
            .border_t_1()
            .border_color(theme::hairline_soft())
            .bg(theme::shell())
            .child(
                div().relative().h_full().child(
                    desktop_tool_button(
                        "desktop-launcher",
                        IconName::Rocket,
                        "启动台",
                        self.desktop.launcher.is_some(),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_app_launcher(window, cx);
                    }))
                    .test_support(),
                ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(1.))
                    .h(px(28.))
                    .mx(px(3.))
                    .bg(theme::hairline()),
            )
            .child(
                h_flex()
                    .min_w(px(0.))
                    .flex_1()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .gap(px(2.))
                    .overflow_hidden()
                    .children(app_buttons),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(1.))
                    .h(px(28.))
                    .mx(px(3.))
                    .bg(theme::hairline()),
            )
            .child(
                desktop_tool_button(
                    "desktop-app-manager",
                    IconName::LayoutGrid,
                    "应用",
                    self.desktop.apps_dialog_open,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_desktop_apps(window, cx);
                }))
                .test_support(),
            )
            .child(
                div()
                    .relative()
                    .h_full()
                    .child(
                        desktop_tool_button(
                            "desktop-notifications",
                            if dnd {
                                IconName::BellOff
                            } else {
                                IconName::Bell
                            },
                            "通知",
                            self.desktop.notification_center_open,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_notification_center(window, cx);
                        }))
                        .test_support(),
                    )
                    .when(unread > 0, |this| this.child(badge)),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn desktop_apps_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self
            .desktop
            .apps
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let section = entry.section;
                let first = index == 0;
                let last = index + 1 == self.desktop.apps.entries.len();
                let action_button = |id: String,
                                     icon: IconName,
                                     label: &'static str,
                                     disabled: bool,
                                     active: bool| {
                    v_flex()
                        .id(id)
                        .w(px(58.))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .gap(px(2.))
                        .py(px(5.))
                        .rounded(px(7.))
                        .when(active, |this| this.bg(theme::surface_hover()))
                        .when(!disabled, |this| {
                            this.cursor_pointer()
                                .hover(|style| style.bg(theme::surface_raised()))
                        })
                        .opacity(if disabled { 0.36 } else { 1. })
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
                                .text_size(px(9.))
                                .text_color(if active {
                                    theme::text_body()
                                } else {
                                    theme::text_faint()
                                })
                                .child(label),
                        )
                        .test_support()
                };

                let up = action_button(
                    format!("desktop-app-up-{}", section.id()),
                    IconName::ArrowUp,
                    "上移",
                    first,
                    false,
                );
                let up = if first {
                    up
                } else {
                    up.on_click(cx.listener(move |this, _, _, cx| {
                        this.move_desktop_app(section, -1, cx);
                    }))
                };
                let down = action_button(
                    format!("desktop-app-down-{}", section.id()),
                    IconName::ArrowDown,
                    "下移",
                    last,
                    false,
                );
                let down = if last {
                    down
                } else {
                    down.on_click(cx.listener(move |this, _, _, cx| {
                        this.move_desktop_app(section, 1, cx);
                    }))
                };
                let pin = action_button(
                    format!("desktop-app-pin-{}", section.id()),
                    if entry.pinned {
                        IconName::PinOff
                    } else {
                        IconName::Pin
                    },
                    if entry.pinned {
                        "取消固定"
                    } else {
                        "固定"
                    },
                    entry.hidden,
                    entry.pinned,
                );
                let pin = if entry.hidden {
                    pin
                } else {
                    pin.on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_desktop_app_pin(section, cx);
                    }))
                };
                let visibility = action_button(
                    format!("desktop-app-hide-{}", section.id()),
                    if entry.hidden {
                        IconName::Eye
                    } else {
                        IconName::EyeOff
                    },
                    if entry.hidden { "恢复" } else { "隐藏" },
                    false,
                    entry.hidden,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.toggle_desktop_app_hidden(section, window, cx);
                }));
                let open = action_button(
                    format!("desktop-app-open-{}", section.id()),
                    IconName::ExternalLink,
                    "打开",
                    entry.hidden,
                    false,
                );
                let open = if entry.hidden {
                    open
                } else {
                    open.on_click(cx.listener(move |this, _, window, cx| {
                        this.open_desktop_app(section, window, cx);
                    }))
                };

                h_flex()
                    .id(format!("desktop-app-row-{}", section.id()))
                    .w_full()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if entry.hidden {
                        theme::hairline_soft()
                    } else {
                        theme::hairline()
                    })
                    .bg(if entry.hidden {
                        theme::surface_inset().opacity(0.72)
                    } else {
                        theme::surface_raised().opacity(0.48)
                    })
                    .when(entry.hidden, |this| this.opacity(0.66))
                    .child(
                        div()
                            .w(px(20.))
                            .text_center()
                            .font_family("monospace")
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child(format!("{:02}", index + 1)),
                    )
                    .child(icon_tile(section_icon(section), theme::accent(), 34.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child(section.label()),
                                    )
                                    .when(entry.pinned && !entry.hidden, |this| {
                                        this.child(desktop_state_chip("Dock", theme::blue()))
                                    })
                                    .when(section == self.model.active_section, |this| {
                                        this.child(desktop_state_chip("当前", theme::success()))
                                    })
                                    .when(entry.hidden, |this| {
                                        this.child(desktop_state_chip("已隐藏", theme::warning()))
                                    }),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(10.))
                                    .text_color(theme::text_faint())
                                    .child(format!("{} · {}", section.id(), section.description())),
                            ),
                    )
                    .child(up)
                    .child(down)
                    .child(pin)
                    .child(visibility)
                    .child(open)
                    .test_support()
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        let hidden_count = self
            .desktop
            .apps
            .entries
            .iter()
            .filter(|entry| entry.hidden)
            .count();
        let pinned_count = self.desktop.apps.pinned_sections().len();

        div()
            .id("desktop-apps-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(if theme::is_dark() {
                theme::hex(0x05080CD8)
            } else {
                theme::hex(0x17223166)
            })
            .key_context("DesktopApps")
            .when_some(self.desktop.overlay_focus.clone(), |this, focus| {
                this.track_focus(&focus)
            })
            .on_action(cx.listener(|this, _: &DesktopOverlayClose, window, cx| {
                this.close_desktop_overlays(window, cx);
            }))
            .child(
                v_flex()
                    .id("desktop-apps-dialog")
                    .w(px(760.))
                    .max_h(px(720.))
                    .overflow_hidden()
                    .rounded(px(14.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .test_support()
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(11.))
                            .px(px(18.))
                            .py(px(14.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(IconName::LayoutGrid, theme::blue(), 38.))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child("应用与 Dock"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(theme::text_muted())
                                            .child(format!(
                                                "{} 个应用 · {} 个固定到 Dock · {} 个已隐藏；顺序与显示偏好仅保存本机",
                                                self.desktop.apps.entries.len(),
                                                pinned_count,
                                                hidden_count
                                            )),
                                    ),
                            )
                            .child(
                                Button::new("desktop-apps-reset")
                                    .secondary()
                                    .h(px(30.))
                                    .px(px(10.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.reset_desktop_apps(cx);
                                    }))
                                    .label("恢复默认"),
                            )
                            .child(
                                div()
                                    .id("desktop-apps-close")
                                    .size(px(30.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(8.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_desktop_apps(window, cx);
                                    }))
                                    .child(theme::icon(IconName::X, 15., theme::text_muted()))
                                    .test_support(),
                            ),
                    )
                    .when_some(self.desktop.apps_dialog_error.clone(), |this, error| {
                        this.child(
                            div()
                                .px(px(16.))
                                .pt(px(10.))
                                .child(notice_banner(
                                    theme::warning(),
                                    IconName::TriangleAlert,
                                    error,
                                ))
                                .test_support(),
                        )
                    })
                    .child(
                        v_flex()
                            .id("desktop-apps-list")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .p(px(12.))
                            .gap(px(6.))
                            .children(rows)
                            .test_support(),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .px(px(18.))
                            .py(px(11.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child("隐藏的应用会从侧栏、Dock、启动台和命令面板中移除，可随时恢复。"),
                            )
                            .child(
                                Button::new("desktop-apps-done")
                                    .primary()
                                    .h(px(32.))
                                    .px(px(14.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_desktop_apps(window, cx);
                                    }))
                                    .label("完成"),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn notification_center_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let now = current_time_ms();
        let unread = self.desktop.unread_notification_count();
        let dnd = self.desktop.notification_policy.do_not_disturb;
        let selected_filter = self.desktop.notification_filter;
        let notifications = self.desktop.filtered_notifications();

        let filter_button = |key: &'static str,
                             label: String,
                             filter: Option<NotificationCategory>,
                             active: bool| {
            let count = self
                .desktop
                .notifications
                .iter()
                .filter(|notification| filter.is_none_or(|filter| notification.category == filter))
                .count();
            div()
                .id(format!("notification-filter-{key}"))
                .h(px(26.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(7.))
                .when(active, |this| this.bg(theme::surface_hover()))
                .cursor_pointer()
                .hover(|style| style.bg(theme::surface_raised()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_notification_filter(filter, cx);
                }))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_medium()
                        .text_color(if active {
                            theme::text_strong()
                        } else {
                            theme::text_muted()
                        })
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(theme::text_faint())
                        .child(count.to_string()),
                )
                .test_support()
        };

        let rows = notifications
            .into_iter()
            .map(|notification| {
                let tone = notification_tone(notification.severity);
                let id = notification.id;
                let category = notification.category;
                h_flex()
                    .id(format!("notification-row-{id}"))
                    .w_full()
                    .flex_shrink_0()
                    .items_start()
                    .gap(px(10.))
                    .px(px(11.))
                    .py(px(9.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if notification.read || notification.silenced {
                        theme::hairline_soft()
                    } else {
                        tone.opacity(0.42)
                    })
                    .bg(if notification.read || notification.silenced {
                        theme::surface_raised().opacity(0.28)
                    } else {
                        tone.opacity(0.07)
                    })
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::surface_raised()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mark_desktop_notification_read(id, cx);
                    }))
                    .child(
                        div()
                            .mt(px(2.))
                            .size(px(28.))
                            .flex_shrink_0()
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(tone.opacity(0.12))
                            .border_1()
                            .border_color(tone.opacity(0.25))
                            .child(theme::icon(notification.severity.icon(), 14., tone)),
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
                                    .child(desktop_state_chip(notification.category.label(), tone))
                                    .child(
                                        div()
                                            .min_w(px(0.))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(11.))
                                            .font_medium()
                                            .text_color(theme::text_body())
                                            .child(notification.source.clone()),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(9.5))
                                            .text_color(theme::text_faint())
                                            .child(format_relative_time(
                                                notification.created_at_ms,
                                                now,
                                            )),
                                    )
                                    .when(!notification.read && !notification.silenced, |this| {
                                        this.child(div().size(px(6.)).rounded(px(999.)).bg(tone))
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .line_height(px(17.))
                                    .text_color(if notification.read || notification.silenced {
                                        theme::text_muted()
                                    } else {
                                        theme::text_strong()
                                    })
                                    .child(notification.summary.clone()),
                            )
                            .when(notification.silenced, |this| {
                                this.child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(theme::text_faint())
                                        .child("免打扰期间静默记录"),
                                )
                            })
                            .when(!notification.read || notification.silenced, |this| {
                                this.child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .id(format!("notification-go-{id}"))
                                                .text_size(px(10.))
                                                .font_medium()
                                                .text_color(tone)
                                                .cursor_pointer()
                                                .hover(|style| style.opacity(0.75))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.open_desktop_notification_target(
                                                            id, window, cx,
                                                        );
                                                    },
                                                ))
                                                .child(format!(
                                                    "前往{}",
                                                    category.section().label()
                                                ))
                                                .test_support(),
                                        )
                                        .when(!notification.read, |this| {
                                            this.child(
                                                div()
                                                    .text_size(px(10.))
                                                    .text_color(theme::text_faint())
                                                    .child("点击本条标为已读"),
                                            )
                                        }),
                                )
                            }),
                    )
                    .test_support()
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        let filters = std::iter::once(filter_button(
            "all",
            "全部".to_owned(),
            None,
            selected_filter.is_none(),
        ))
        .chain(NotificationCategory::ALL.into_iter().map(|category| {
            filter_button(
                category.id(),
                category.label().to_owned(),
                Some(category),
                selected_filter == Some(category),
            )
        }))
        .collect::<Vec<_>>();

        div()
            .id("notification-center-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_start()
            .justify_end()
            .pr(px(18.))
            .pt(px(48.))
            .bg(if theme::is_dark() {
                theme::hex(0x05080CB8)
            } else {
                theme::hex(0x17223144)
            })
            .key_context("NotificationCenter")
            .when_some(self.desktop.overlay_focus.clone(), |this, focus| {
                this.track_focus(&focus)
            })
            .on_action(cx.listener(|this, _: &DesktopOverlayClose, window, cx| {
                this.close_desktop_overlays(window, cx);
            }))
            .child(
                v_flex()
                    .id("notification-center")
                    .w(px(540.))
                    .max_h(px(680.))
                    .overflow_hidden()
                    .rounded(px(14.))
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
                            .px(px(16.))
                            .py(px(13.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(
                                if dnd { IconName::BellOff } else { IconName::Bell },
                                if dnd {
                                    theme::text_faint()
                                } else {
                                    theme::blue()
                                },
                                36.,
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
                                            .child("通知中心"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child(format!(
                                                "{} 条未读 · 本次会话共 {} 条安全摘要，不持久化通知正文",
                                                unread,
                                                self.desktop.notifications.len()
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .id("notification-dnd-toggle")
                                    .h(px(29.))
                                    .px(px(9.))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(if dnd {
                                        theme::warning().opacity(0.5)
                                    } else {
                                        theme::hairline_soft()
                                    })
                                    .bg(if dnd {
                                        theme::warning().opacity(0.12)
                                    } else {
                                        theme::surface_raised()
                                    })
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_notification_dnd(cx);
                                    }))
                                    .child(theme::icon(
                                        if dnd { IconName::BellOff } else { IconName::Bell },
                                        13.,
                                        if dnd {
                                            theme::warning()
                                        } else {
                                            theme::text_muted()
                                        },
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_medium()
                                            .text_color(if dnd {
                                                theme::warning()
                                            } else {
                                                theme::text_body()
                                            })
                                            .child(if dnd {
                                                "免打扰中"
                                            } else {
                                                "免打扰"
                                            }),
                                    )
                                    .test_support(),
                            )
                            .child(
                                div()
                                    .id("notification-center-close")
                                    .size(px(29.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(8.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_notification_center(window, cx);
                                    }))
                                    .child(theme::icon(IconName::X, 14., theme::text_muted()))
                                    .test_support(),
                            ),
                    )
                    .when(dnd, |this| {
                        this.child(
                            div()
                                .id("notification-dnd-banner")
                                .px(px(14.))
                                .pt(px(10.))
                                .child(notice_banner(
                                    theme::warning(),
                                    IconName::BellOff,
                                    "免打扰已开启：新事件会静默归档，不增加未读角标，也不会弹出提示。",
                                ))
                                .test_support(),
                        )
                    })
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(4.))
                            .px(px(12.))
                            .py(px(9.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .items_center()
                                    .gap(px(3.))
                                    .children(filters),
                            )
                            .child(
                                div()
                                    .id("notification-mark-all-read")
                                    .h(px(26.))
                                    .px(px(7.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(7.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mark_all_desktop_notifications_read(cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(if unread > 0 {
                                                theme::blue()
                                            } else {
                                                theme::text_faint()
                                            })
                                            .child("全部已读"),
                                    )
                                    .test_support(),
                            )
                            .child(
                                div()
                                    .id("notification-clear")
                                    .size(px(26.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(7.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::danger().opacity(0.12)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_desktop_notifications(cx);
                                    }))
                                    .child(theme::icon(
                                        IconName::Trash,
                                        13.,
                                        theme::text_muted(),
                                    ))
                                    .test_support(),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("notification-list")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .p(px(10.))
                            .gap(px(6.))
                            .when(rows.is_empty(), |this| {
                                this.child(
                                    v_flex()
                                        .id("notification-empty")
                                        .w_full()
                                        .py(px(52.))
                                        .items_center()
                                        .gap(px(8.))
                                        .child(theme::icon(
                                            IconName::BellOff,
                                            24.,
                                            theme::text_faint(),
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(theme::text_muted())
                                                .child(if selected_filter.is_some() {
                                                    "当前分类没有通知"
                                                } else {
                                                    "暂无通知"
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(theme::text_faint())
                                                .child("系统盘点、同步结果与终端触发器事件会出现在这里"),
                                        )
                                        .test_support(),
                                )
                            })
                            .children(rows)
                            .test_support(),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(7.))
                            .px(px(14.))
                            .py(px(9.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(theme::icon(
                                IconName::ShieldCheck,
                                12.,
                                theme::text_faint(),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child("通知只保存脱敏摘要；终端正文、命令输出与同步载荷不会进入通知中心。"),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn app_launcher_overlay(
        &self,
        launcher: &AppLauncher,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = launcher.input.read(cx).value().to_string();
        let entries = self.launcher_entries(&query);
        let empty = entries.is_empty();
        let selected = launcher.selected.min(entries.len().saturating_sub(1));
        let rows = entries
            .iter()
            .enumerate()
            .map(|(index, section)| {
                let section = *section;
                let active = index == selected;
                h_flex()
                    .id(format!("launcher-app-{}", section.id()))
                    .w_full()
                    .h(px(theme::density_value(42., 48.)))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(10.))
                    .px(px(10.))
                    .rounded(px(9.))
                    .bg(if active {
                        theme::surface_hover()
                    } else {
                        theme::transparent()
                    })
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::surface_raised()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_app_launcher(window, cx);
                        this.enter_section(section, window, cx);
                    }))
                    .child(icon_tile(section_icon(section), theme::accent(), 30.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(1.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_medium()
                                            .text_color(if active {
                                                theme::text_strong()
                                            } else {
                                                theme::text_body()
                                            })
                                            .child(section.label()),
                                    )
                                    .when(self.desktop.apps.is_pinned(section), |this| {
                                        this.child(desktop_state_chip("Dock", theme::blue()))
                                    })
                                    .when(self.desktop.apps.is_recent(section), |this| {
                                        this.child(desktop_state_chip("最近", theme::success()))
                                    }),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(10.))
                                    .text_color(theme::text_faint())
                                    .child(section.description()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_family("monospace")
                            .text_color(theme::text_faint())
                            .child(section.id()),
                    )
                    .test_support()
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        #[cfg(target_os = "macos")]
        let shortcut = "⌘⇧Space";
        #[cfg(not(target_os = "macos"))]
        let shortcut = "Ctrl+Shift+Space";

        div()
            .id("app-launcher-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(92.))
            .bg(if theme::is_dark() {
                theme::hex(0x05080CD0)
            } else {
                theme::hex(0x17223166)
            })
            .key_context("AppLauncher")
            .on_action(cx.listener(|this, _: &AppLauncherCancel, window, cx| {
                this.close_app_launcher(window, cx);
            }))
            .on_action(cx.listener(|this, _: &AppLauncherConfirm, window, cx| {
                this.confirm_app_launcher(window, cx);
            }))
            .on_action(cx.listener(|this, _: &AppLauncherSelectNext, _, cx| {
                this.move_app_launcher_selection(1, cx);
            }))
            .on_action(cx.listener(|this, _: &AppLauncherSelectPrevious, _, cx| {
                this.move_app_launcher_selection(-1, cx);
            }))
            .child(
                v_flex()
                    .id("app-launcher")
                    .w(px(610.))
                    .overflow_hidden()
                    .rounded(px(14.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .shadow_lg()
                    .test_support()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(9.))
                            .px(px(14.))
                            .py(px(11.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(theme::icon(IconName::Search, 14., theme::text_muted()))
                            .child(
                                Input::new(&launcher.input)
                                    .id("app-launcher-input")
                                    .w_full(),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(6.))
                                    .py(px(3.))
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_color(theme::hairline_soft())
                                    .bg(theme::surface_raised())
                                    .text_size(px(9.))
                                    .text_color(theme::text_faint())
                                    .child(shortcut),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("app-launcher-results")
                            .max_h(px(360.))
                            .overflow_y_scroll()
                            .p(px(6.))
                            .gap(px(1.))
                            .when(empty, |this| {
                                this.child(
                                    v_flex()
                                        .id("app-launcher-empty")
                                        .w_full()
                                        .py(px(34.))
                                        .items_center()
                                        .gap(px(7.))
                                        .child(theme::icon(
                                            IconName::Rocket,
                                            20.,
                                            theme::text_faint(),
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(theme::text_muted())
                                                .child("没有匹配的可见应用"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(theme::text_faint())
                                                .child("已隐藏的应用可在“应用与 Dock”中恢复"),
                                        )
                                        .test_support(),
                                )
                            })
                            .children(rows)
                            .test_support(),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(7.))
                            .px(px(12.))
                            .py(px(8.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child("↑↓ 选择 · Enter 打开 · Esc 关闭"),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .id("app-launcher-manage")
                                    .h(px(26.))
                                    .px(px(8.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(7.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_desktop_apps_from_launcher(window, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(theme::text_muted())
                                            .child("管理应用"),
                                    )
                                    .test_support(),
                            )
                            .child(
                                div()
                                    .id("app-launcher-shortcuts")
                                    .h(px(26.))
                                    .px(px(8.))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .rounded(px(7.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_shortcut_help_from_launcher(window, cx);
                                    }))
                                    .child(theme::icon(
                                        IconName::Keyboard,
                                        12.,
                                        theme::text_muted(),
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(theme::text_muted())
                                            .child("快捷键"),
                                    )
                                    .test_support(),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn shortcut_help_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let shortcuts = desktop_shortcut_docs();
        let rows = shortcuts
            .into_iter()
            .map(|shortcut| {
                h_flex()
                    .id(format!("shortcut-help-{}", shortcut.id))
                    .w_full()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(12.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .bg(theme::surface_raised().opacity(0.42))
                    .child(
                        div()
                            .min_w(px(150.))
                            .max_w(px(210.))
                            .px(px(8.))
                            .py(px(5.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme::hairline())
                            .bg(theme::surface_inset())
                            .font_family("monospace")
                            .text_size(px(10.5))
                            .text_color(theme::text_strong())
                            .child(shortcut.keys),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_medium()
                                    .text_color(theme::text_body())
                                    .child(shortcut.action),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_faint())
                                    .child(shortcut.detail),
                            ),
                    )
                    .test_support()
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        div()
            .id("shortcut-help-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(if theme::is_dark() {
                theme::hex(0x05080CD0)
            } else {
                theme::hex(0x17223166)
            })
            .key_context("ShortcutHelp")
            .when_some(self.desktop.overlay_focus.clone(), |this, focus| {
                this.track_focus(&focus)
            })
            .on_action(cx.listener(|this, _: &DesktopOverlayClose, window, cx| {
                this.close_desktop_overlays(window, cx);
            }))
            .child(
                v_flex()
                    .id("shortcut-help")
                    .w(px(560.))
                    .max_h(px(660.))
                    .overflow_hidden()
                    .rounded(px(14.))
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
                            .px(px(16.))
                            .py(px(13.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(IconName::Keyboard, theme::violet(), 36.))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child("快捷键"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child("所有键位仅作用于当前 OrbitDesk 应用窗口"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("shortcut-help-close")
                                    .size(px(29.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(8.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_shortcut_help(window, cx);
                                    }))
                                    .child(theme::icon(IconName::X, 14., theme::text_muted()))
                                    .test_support(),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("shortcut-help-list")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .p(px(12.))
                            .gap(px(5.))
                            .children(rows)
                            .test_support(),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_start()
                            .gap(px(7.))
                            .px(px(14.))
                            .py(px(10.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(theme::icon(
                                IconName::Info,
                                12.,
                                theme::text_faint(),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child("当前版本不注册操作系统级全局热键，最小化或切换到其他应用后不会抢占系统按键。终端内沿用终端键盘语义，F1 可用于远端会话。"),
                            ),
                    ),
            )
            .into_any_element()
    }
}

fn desktop_state_chip(label: &str, tone: Hsla) -> AnyElement {
    div()
        .flex_shrink_0()
        .px(px(6.))
        .py(px(2.))
        .rounded(px(999.))
        .bg(tone.opacity(0.11))
        .border_1()
        .border_color(tone.opacity(0.24))
        .text_size(px(8.5))
        .font_medium()
        .text_color(tone)
        .child(label.to_owned())
        .into_any_element()
}

struct DesktopShortcutDoc {
    id: &'static str,
    keys: &'static str,
    action: &'static str,
    detail: &'static str,
}

fn desktop_shortcut_docs() -> Vec<DesktopShortcutDoc> {
    #[cfg(target_os = "macos")]
    let palette = "⌘K";
    #[cfg(not(target_os = "macos"))]
    let palette = "Ctrl+K";
    #[cfg(target_os = "macos")]
    let launcher = "⌘⇧Space";
    #[cfg(not(target_os = "macos"))]
    let launcher = "Ctrl+Shift+Space";
    #[cfg(target_os = "macos")]
    let notifications = "⌘⇧N";
    #[cfg(not(target_os = "macos"))]
    let notifications = "Ctrl+Shift+N";
    #[cfg(target_os = "macos")]
    let shortcuts = "⌘⇧H / F1";
    #[cfg(not(target_os = "macos"))]
    let shortcuts = "Ctrl+Shift+H / F1";
    #[cfg(target_os = "macos")]
    let sidebar = "⌘B";
    #[cfg(not(target_os = "macos"))]
    let sidebar = "Ctrl+Shift+B";

    vec![
        DesktopShortcutDoc {
            id: "palette",
            keys: palette,
            action: "打开命令面板",
            detail: "搜索页面、主机与常用操作；支持方向键与 Enter",
        },
        DesktopShortcutDoc {
            id: "terminal-palette",
            keys: "Ctrl+Shift+P",
            action: "终端内打开命令面板",
            detail: "保留终端键盘语义，不劫持 Cmd/Ctrl+K",
        },
        DesktopShortcutDoc {
            id: "launcher",
            keys: launcher,
            action: "打开应用启动台",
            detail: "按可见应用筛选并快速切换，配合最近使用标记",
        },
        DesktopShortcutDoc {
            id: "notifications",
            keys: notifications,
            action: "打开通知中心",
            detail: "查看系统、同步、终端与桌面安全摘要",
        },
        DesktopShortcutDoc {
            id: "shortcuts",
            keys: shortcuts,
            action: "打开快捷键帮助",
            detail: "F1 在终端外可用，避免占用远端 F1 功能键",
        },
        DesktopShortcutDoc {
            id: "sidebar",
            keys: sidebar,
            action: "折叠或展开侧栏",
            detail: "保留 Rail 图标导航与 Dock 入口",
        },
    ]
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;
    use orbit_runtime::{NativeRuntime, RuntimePaths, SystemInventory};

    use super::{
        AppRegistryState, DesktopState, NotificationCategory, NotificationPolicy,
        NotificationSeverity, load_desktop_state, sanitize_notification_text,
    };
    use crate::app::{OrbitShell, SystemState};
    use crate::model::AppSection;
    use crate::theme;

    #[test]
    fn desktop_preferences_normalize_corrupt_data_and_roundtrip() {
        let stored = serde_json::json!({
            "apps": [
                {"id": "system", "pinned": false, "hidden": false},
                {"id": "system", "pinned": true, "hidden": true},
                {"id": "unknown", "pinned": true},
                {"id": "terminal", "pinned": true, "hidden": false}
            ],
            "recent": ["system", "terminal", "system", "unknown"],
            "appearance": {
                "mode": "light",
                "highContrast": true,
                "reducedMotion": true,
                "density": "comfortable"
            },
            "notifications": {
                "doNotDisturb": true,
                "categories": {"system": false, "sync": true, "terminal": false}
            }
        });
        let state = DesktopState::from_preferences(Some(&stored), false);
        assert_eq!(
            state.apps.entries[0].section,
            AppSection::System,
            "valid stored order is retained"
        );
        assert!(state.apps.entries[0].hidden);
        assert_eq!(state.apps.entries[1].section, AppSection::Terminal);
        assert_eq!(
            state.apps.recent,
            vec![AppSection::System, AppSection::Terminal]
        );
        assert_eq!(state.appearance.mode, theme::AppearanceMode::Light);
        assert!(state.appearance.high_contrast);
        assert!(state.appearance.reduced_motion);
        assert_eq!(state.appearance.density, theme::UiDensity::Comfortable);
        assert!(state.notification_policy.do_not_disturb);
        assert!(!state.notification_policy.system);
        assert!(!state.notification_policy.terminal);
        assert!(state.notification_policy.sync);
        assert!(state.notification_policy.desktop);
        assert_eq!(
            state.apps.entries.len(),
            AppSection::ALL.len(),
            "missing built-in apps are appended without dropping stored entries"
        );

        let encoded = state.to_preferences();
        let decoded = DesktopState::from_preferences(Some(&encoded), false);
        assert_eq!(decoded.apps, state.apps);
        assert_eq!(decoded.appearance, state.appearance);
        assert_eq!(decoded.notification_policy, state.notification_policy);

        let malformed = serde_json::json!({
            "apps": "not-an-array",
            "recent": [42, "missing"],
            "appearance": {"mode": "neon", "density": 4, "highContrast": "yes"},
            "notifications": {
                "doNotDisturb": "yes",
                "categories": {"system": "off"}
            }
        });
        let fallback = DesktopState::from_preferences(Some(&malformed), false);
        assert_eq!(fallback.apps, AppRegistryState::default());
        assert_eq!(fallback.appearance, theme::AppearanceSettings::default());
        assert_eq!(fallback.notification_policy, NotificationPolicy::default());

        let all_hidden = serde_json::json!({
            "apps": AppSection::ALL.iter().map(|section| {
                serde_json::json!({"id": section.id(), "pinned": true, "hidden": true})
            }).collect::<Vec<_>>()
        });
        let restored = DesktopState::from_preferences(Some(&all_hidden), false);
        assert!(
            !restored.apps.visible_sections().is_empty(),
            "corrupt all-hidden state must leave at least one app recoverable"
        );
    }

    #[test]
    fn notification_sanitizer_redacts_credentials_and_bounds_output() {
        let sanitized = sanitize_notification_text(
            "同步失败\nAuthorization: Bearer top-secret-token password=hunter2 \
             https://alice:letmein@example.test/path?token=abc",
            220,
        );
        assert!(!sanitized.contains("top-secret-token"));
        assert!(!sanitized.contains("hunter2"));
        assert!(!sanitized.contains("letmein"));
        assert!(!sanitized.contains("token=abc"));
        assert!(sanitized.contains("[已脱敏]"));
        assert!(!sanitized.contains('\n'));
        assert_eq!(
            sanitize_notification_text("-----BEGIN OPENSSH PRIVATE KEY-----", 200),
            "[已脱敏]"
        );
        let bounded = sanitize_notification_text(&"安".repeat(300), 40);
        assert_eq!(bounded.chars().count(), 41);
        assert!(bounded.ends_with('…'));
    }

    #[test]
    fn app_registry_controls_order_visibility_and_last_visible_guard() {
        let mut registry = AppRegistryState::default();
        assert_eq!(registry.pinned_sections().len(), 8);
        assert!(registry.toggle_pinned(AppSection::KnownHosts));
        assert!(registry.is_pinned(AppSection::KnownHosts));
        assert!(registry.move_entry(AppSection::KnownHosts, -1));
        let known_index = registry
            .entries
            .iter()
            .position(|entry| entry.section == AppSection::KnownHosts)
            .expect("known hosts");
        let logs_index = registry
            .entries
            .iter()
            .position(|entry| entry.section == AppSection::Logs)
            .expect("logs");
        assert!(known_index < logs_index);
        assert_eq!(registry.entries[0].section, AppSection::Fleet);
        assert!(!registry.move_entry(AppSection::Fleet, -1));
        assert!(!registry.move_entry(AppSection::Apps, 1));

        assert!(registry.record_recent(AppSection::System));
        assert!(registry.record_recent(AppSection::Files));
        assert!(!registry.record_recent(AppSection::Files));
        assert_eq!(registry.recent, vec![AppSection::Files, AppSection::System]);

        for section in AppSection::ALL {
            if section
                != registry
                    .entries
                    .iter()
                    .find(|entry| !entry.hidden)
                    .map(|entry| entry.section)
                    .unwrap_or(AppSection::Fleet)
            {
                let _ = registry.set_hidden(section, true);
            }
        }
        let visible = registry.visible_sections();
        assert_eq!(visible.len(), 1);
        assert_eq!(
            registry.set_hidden(visible[0], true).err(),
            Some("至少需要保留一个可见应用")
        );
    }

    #[gpui_kit::test]
    fn dock_registry_pins_hides_reorders_and_opens_apps(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

        cx.update(|window, app| {
            window.render_frame(app);
            assert!(window.try_find("desktop-dock").is_some());
            assert!(window.try_find("dock-app-fleet").is_some());
            assert!(window.try_find("dock-app-sync").is_some());
            assert!(window.try_find("dock-app-known-hosts").is_none());

            window.click("desktop-app-manager", app);
            window.render_frame(app);
            assert!(window.try_find("desktop-apps-dialog").is_some());
            assert!(window.try_find("desktop-app-row-known-hosts").is_some());

            window.click("desktop-app-pin-known-hosts", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .desktop
                    .apps
                    .is_pinned(AppSection::KnownHosts)
            );
            assert!(window.try_find("dock-app-known-hosts").is_some());

            window.click("desktop-app-up-known-hosts", app);
            window.render_frame(app);
            let entries = &view.read(app).desktop.apps.entries;
            let known = entries
                .iter()
                .position(|entry| entry.section == AppSection::KnownHosts)
                .expect("known hosts");
            let snippets = entries
                .iter()
                .position(|entry| entry.section == AppSection::Snippets)
                .expect("snippets");
            assert!(known < snippets);

            window.click("desktop-app-open-files", app);
            window.render_frame(app);
            assert_eq!(view.read(app).model.active_section, AppSection::Files);
            assert!(!view.read(app).desktop.apps_dialog_open);
            assert_eq!(view.read(app).desktop.apps.recent[0], AppSection::Files);

            window.click("desktop-app-manager", app);
            window.render_frame(app);
            window.click("desktop-app-hide-known-hosts", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .desktop
                    .apps
                    .entry(AppSection::KnownHosts)
                    .is_some_and(|entry| entry.hidden)
            );
            assert!(window.try_find("dock-app-known-hosts").is_none());

            window.click("desktop-apps-reset", app);
            window.render_frame(app);
            assert_eq!(
                view.read(app).desktop.apps.entries,
                AppRegistryState::default().entries
            );
            assert!(view.read(app).desktop.apps.recent.is_empty());
            window.click("desktop-apps-done", app);
            window.render_frame(app);
            assert!(window.try_find("desktop-apps-dialog").is_none());
            assert!(window.try_find("dock-app-known-hosts").is_none());
        });
    }

    #[gpui_kit::test]
    fn desktop_appearance_notifications_and_dock_order_persist_in_runtime(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let temp = tempfile::tempdir().expect("tempdir");
        let paths = RuntimePaths::for_data_dir(temp.path());
        let runtime = NativeRuntime::open(paths.clone()).expect("runtime");
        let (view, cx) =
            cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

        cx.update(|window, app| {
            window.render_frame(app);
            window.click("dock-app-fleet", app);
            window.render_frame(app);
            window.click("desktop-app-manager", app);
            window.render_frame(app);
            window.click("desktop-app-pin-known-hosts", app);
            window.render_frame(app);
            window.click("desktop-apps-close", app);
            window.render_frame(app);
            window.click("open-settings", app);
            window.render_frame(app);
            assert!(window.try_find("settings-appearance-system").is_none());
            window.click("settings-desktop-expand", app);
            window.render_frame(app);
            assert!(window.try_find("settings-appearance-system").is_some());
            assert!(window.try_find("settings-high-contrast").is_some());
            assert!(window.try_find("settings-dnd").is_some());
            assert!(window.try_find("settings-app-registry").is_some());

            window.click("settings-appearance-light", app);
            window.click("settings-high-contrast", app);
            window.click("settings-reduced-motion", app);
            window.click("settings-dnd", app);
            window.click("settings-notify-desktop", app);
            window.click("settings-density-comfortable", app);
            window.render_frame(app);

            let shell = view.read(app);
            assert_eq!(shell.desktop.appearance.mode, theme::AppearanceMode::Light);
            assert!(shell.desktop.appearance.high_contrast);
            assert!(shell.desktop.appearance.reduced_motion);
            assert_eq!(
                shell.desktop.appearance.density,
                theme::UiDensity::Comfortable
            );
            assert!(shell.desktop.notification_policy.do_not_disturb);
            assert!(!shell.desktop.notification_policy.desktop);
            assert_eq!(theme::current_settings(), shell.desktop.appearance);
            assert!(!theme::is_dark());
            assert!(!theme::motion_enabled());

            window.click("settings-done", app);
            window.render_frame(app);
        });

        let reopened = NativeRuntime::open(paths).expect("reopen");
        let restored = load_desktop_state(&reopened);
        assert_eq!(restored.appearance.mode, theme::AppearanceMode::Light);
        assert!(restored.appearance.high_contrast);
        assert!(restored.appearance.reduced_motion);
        assert_eq!(restored.appearance.density, theme::UiDensity::Comfortable);
        assert!(restored.notification_policy.do_not_disturb);
        assert!(!restored.notification_policy.desktop);
        assert!(restored.apps.is_pinned(AppSection::KnownHosts));
        assert_eq!(restored.apps.recent.first(), Some(&AppSection::Fleet));

        cx.update(|window, app| {
            theme::apply_settings(app, Some(window), &theme::AppearanceSettings::default());
        });
    }

    #[gpui_kit::test]
    fn app_launcher_shortcuts_filter_select_and_restore_focus(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(super::super::bind_command_keys);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

        cx.update(|window, app| {
            window.render_frame(app);
            let shell_focus = view
                .read(app)
                .shell_focus
                .clone()
                .expect("shell focus handle");
            shell_focus.focus(window, app);
            window.render_frame(app);

            #[cfg(target_os = "macos")]
            let launcher_shortcut = "cmd-shift-space";
            #[cfg(not(target_os = "macos"))]
            let launcher_shortcut = "ctrl-shift-space";
            #[cfg(target_os = "macos")]
            let palette_shortcut = "cmd-k";
            #[cfg(not(target_os = "macos"))]
            let palette_shortcut = "ctrl-k";
            #[cfg(target_os = "macos")]
            let shortcut_help = "cmd-shift-h";
            #[cfg(not(target_os = "macos"))]
            let shortcut_help = "ctrl-shift-h";

            window.press(launcher_shortcut, app);
            window.render_frame(app);
            assert!(window.try_find("app-launcher").is_some());
            assert!(window.try_find("app-launcher-input").is_some());
            assert!(view.read(app).desktop.launcher.is_some());
            assert!(window.try_find("launcher-app-fleet").is_some());
            assert!(window.try_find("launcher-app-system").is_some());

            window.input("系统", app);
            window.render_frame(app);
            assert!(window.try_find("launcher-app-system").is_some());
            assert!(window.try_find("launcher-app-fleet").is_none());
            window.press("enter", app);
            window.render_frame(app);
            assert_eq!(view.read(app).model.active_section, AppSection::System);
            assert!(view.read(app).desktop.launcher.is_none());
            assert_eq!(
                view.read(app).desktop.apps.recent.first(),
                Some(&AppSection::System)
            );

            window.press(palette_shortcut, app);
            window.render_frame(app);
            assert!(window.try_find("command-palette").is_some());
            assert!(view.read(app).command_palette.is_some());
            window.press("escape", app);
            window.render_frame(app);
            assert!(view.read(app).command_palette.is_none());

            window.press(shortcut_help, app);
            window.render_frame(app);
            assert!(window.try_find("shortcut-help").is_some());
            assert!(window.try_find("shortcut-help-launcher").is_some());
            assert!(window.try_find("shortcut-help-terminal-palette").is_some());
            window.click("shortcut-help-close", app);
            window.render_frame(app);
            assert!(window.try_find("shortcut-help").is_none());

            window.press(launcher_shortcut, app);
            window.render_frame(app);
            assert!(window.try_find("app-launcher").is_some());
            window.click("app-launcher-shortcuts", app);
            window.render_frame(app);
            assert!(window.try_find("app-launcher").is_none());
            assert!(window.try_find("shortcut-help").is_some());
            window.press("escape", app);
            window.render_frame(app);
            assert!(window.try_find("shortcut-help").is_none());
        });
    }

    #[gpui_kit::test]
    fn notification_center_uses_real_events_redacts_and_applies_dnd(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

        cx.update(|window, app| {
            window.render_frame(app);
            assert_eq!(view.read(app).desktop.unread_notification_count(), 2);
            assert!(window.try_find("desktop-notification-badge").is_some());

            window.click("desktop-notifications", app);
            window.render_frame(app);
            assert!(window.try_find("notification-center").is_some());
            assert!(window.try_find("notification-row-1").is_some());
            assert!(window.try_find("notification-row-3").is_some());

            window.click("notification-mark-all-read", app);
            window.render_frame(app);
            assert_eq!(view.read(app).desktop.unread_notification_count(), 0);
            window.click("notification-clear", app);
            window.render_frame(app);
            assert!(view.read(app).desktop.notifications.is_empty());
            assert!(window.try_find("notification-empty").is_some());

            view.update(app, |shell, cx| {
                shell.terminal_triggers.latest_notification =
                    Some(super::super::terminal::TerminalTriggerNotice {
                        id: 77,
                        session_label: "edge-gateway-01".to_owned(),
                        rule_name: "磁盘告警".to_owned(),
                        title: "password=must-not-leak".to_owned(),
                        body: "Authorization: Bearer top-secret".to_owned(),
                        at_ms: 1,
                    });
                shell.sync_workbench.notice = Some(
                    "同步完成 token=hidden-token https://alice:pw@example.test/path".to_owned(),
                );
                shell.system_state = Some(SystemState {
                    node_id: "edge-gateway-01".to_owned(),
                    node_name: "edge-gateway-01".to_owned(),
                    loading: false,
                    error: None,
                    inventory: Some(SystemInventory {
                        hostname: "edge-gateway-01".to_owned(),
                        failed_units: vec!["docker.service".to_owned()],
                        ..Default::default()
                    }),
                });
                cx.notify();
            });
            window.render_frame(app);

            let shell = view.read(app);
            assert_eq!(shell.desktop.notifications.len(), 3);
            assert_eq!(shell.desktop.unread_notification_count(), 3);
            assert!(
                shell
                    .desktop
                    .notifications
                    .iter()
                    .any(|notification| notification.category == NotificationCategory::Terminal)
            );
            assert!(
                shell
                    .desktop
                    .notifications
                    .iter()
                    .any(|notification| notification.category == NotificationCategory::Sync)
            );
            let system = shell
                .desktop
                .notifications
                .iter()
                .find(|notification| notification.category == NotificationCategory::System)
                .expect("system notification");
            assert_eq!(system.severity, NotificationSeverity::Warning);
            assert!(system.summary.contains("1 个失败单元"));
            for notification in &shell.desktop.notifications {
                let joined = format!("{} {}", notification.source, notification.summary);
                assert!(!joined.contains("must-not-leak"));
                assert!(!joined.contains("top-secret"));
                assert!(!joined.contains("hidden-token"));
                assert!(!joined.contains("alice:pw"));
            }

            window.click("notification-dnd-toggle", app);
            window.render_frame(app);
            assert!(view.read(app).desktop.notification_policy.do_not_disturb);
            view.update(app, |shell, cx| {
                shell.sync_workbench.notice = Some("免打扰期间完成的同步".to_owned());
                cx.notify();
            });
            window.render_frame(app);
            let shell = view.read(app);
            assert_eq!(shell.desktop.notifications.len(), 4);
            assert_eq!(
                shell.desktop.unread_notification_count(),
                3,
                "silenced notifications do not increase unread badge"
            );
            assert!(
                shell
                    .desktop
                    .notifications
                    .back()
                    .is_some_and(|item| item.silenced)
            );
            assert!(window.try_find("notification-filter-desktop").is_some());
        });
    }
}

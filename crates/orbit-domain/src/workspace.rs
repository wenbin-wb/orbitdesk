use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceLock {
    #[default]
    Open,
    Locked,
}

impl WorkspaceLock {
    pub fn is_locked(self) -> bool {
        self == Self::Locked
    }

    pub fn is_open(self) -> bool {
        self == Self::Open
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WorkspaceSettings {
    pub auto_refresh: bool,
    pub auto_refresh_configured: bool,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for WorkspaceSettings {
    fn default() -> Self {
        Self {
            auto_refresh: true,
            auto_refresh_configured: true,
            extra: BTreeMap::new(),
        }
    }
}

impl WorkspaceSettings {
    pub fn auto_refresh_enabled(&self) -> bool {
        self.auto_refresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_settings_default_auto_refresh_and_preserve_unknown_fields() {
        let settings: WorkspaceSettings =
            serde_json::from_str(r#"{"theme":"dusk","fontSize":14}"#).expect("deserialize");
        assert!(settings.auto_refresh);
        assert!(settings.auto_refresh_configured);
        assert_eq!(
            settings.extra.get("theme").and_then(|value| value.as_str()),
            Some("dusk")
        );

        let serialized = serde_json::to_value(&settings).expect("serialize");
        assert_eq!(serialized["fontSize"], 14);
        assert_eq!(serialized["autoRefresh"], true);
    }

    #[test]
    fn lock_state_helpers_are_consistent() {
        assert!(WorkspaceLock::Open.is_open());
        assert!(!WorkspaceLock::Open.is_locked());
        assert!(WorkspaceLock::Locked.is_locked());
        assert!(!WorkspaceLock::Locked.is_open());
    }
}

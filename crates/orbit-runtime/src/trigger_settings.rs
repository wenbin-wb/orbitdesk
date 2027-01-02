//! Encrypted persistence and safe import/export for terminal output triggers.

use std::collections::BTreeMap;

use orbit_terminal::{
    OutputTriggerAction, OutputTriggerError, OutputTriggerRule, export_rules_json,
    import_rules_json, validate_trigger_rules,
};
use serde_json::Value;

use crate::error::RuntimeError;
use crate::runtime::NativeRuntime;
use orbit_storage::SecretCodec;

pub const TERMINAL_TRIGGERS_SETTING_KEY: &str = "ui.terminalTriggersEnc";
pub const TERMINAL_TRIGGERS_LEGACY_SETTING_KEY: &str = "ui.terminalTriggers";
pub const MAX_RUNTIME_TRIGGER_RULES: usize = 32;
pub const MAX_TRIGGER_IMPORT_BYTES: usize = 512 * 1024;
const STORED_TRIGGER_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalTriggerImport {
    pub rules: Vec<OutputTriggerRule>,
    pub disabled_dangerous: usize,
}

impl NativeRuntime {
    pub fn load_terminal_triggers_blocking(&self) -> Result<Vec<OutputTriggerRule>, RuntimeError> {
        let codec = self.ai_codec()?;
        let settings = self.settings_blocking()?;
        decode_terminal_triggers(&settings.extra, &codec)
    }

    pub fn save_terminal_triggers_blocking(
        &self,
        rules: Vec<OutputTriggerRule>,
    ) -> Result<(), RuntimeError> {
        validate_runtime_trigger_rules(&rules)?;
        let codec = self.ai_codec()?;
        let encoded = encode_terminal_triggers(&rules, &codec)?;
        let empty = rules.is_empty();
        self.update_settings_blocking(move |settings| {
            settings.extra.remove(TERMINAL_TRIGGERS_LEGACY_SETTING_KEY);
            if empty {
                settings.extra.remove(TERMINAL_TRIGGERS_SETTING_KEY);
            } else {
                settings.extra.insert(
                    TERMINAL_TRIGGERS_SETTING_KEY.to_owned(),
                    Value::String(encoded.clone()),
                );
            }
        })?;
        Ok(())
    }

    pub fn export_terminal_triggers_blocking(&self) -> Result<String, RuntimeError> {
        let rules = self.load_terminal_triggers_blocking()?;
        export_runtime_trigger_rules(&rules)
    }

    pub fn import_terminal_triggers_blocking(
        &self,
        json: &str,
    ) -> Result<Vec<OutputTriggerRule>, RuntimeError> {
        let imported = parse_terminal_trigger_import_with_report(json)?;
        self.save_terminal_triggers_blocking(imported.rules.clone())?;
        Ok(imported.rules)
    }
}

pub fn parse_terminal_trigger_import(json: &str) -> Result<Vec<OutputTriggerRule>, RuntimeError> {
    parse_terminal_trigger_import_with_report(json).map(|import| import.rules)
}

fn parse_terminal_trigger_import_with_report(
    json: &str,
) -> Result<TerminalTriggerImport, RuntimeError> {
    if json.len() > MAX_TRIGGER_IMPORT_BYTES {
        return Err(RuntimeError::InvalidArgument(format!(
            "终端触发器 JSON 超过 {} 字节上限",
            MAX_TRIGGER_IMPORT_BYTES
        )));
    }
    let mut rules = import_rules_json(json).map_err(map_trigger_error)?;
    if rules.len() > MAX_RUNTIME_TRIGGER_RULES {
        return Err(RuntimeError::InvalidArgument(format!(
            "终端触发器最多允许 {} 条规则",
            MAX_RUNTIME_TRIGGER_RULES
        )));
    }
    let mut disabled_dangerous = 0usize;
    for rule in &mut rules {
        if rule_has_dangerous_action(rule) && rule.enabled {
            rule.enabled = false;
            disabled_dangerous += 1;
        }
    }
    validate_runtime_trigger_rules(&rules)?;
    Ok(TerminalTriggerImport {
        rules,
        disabled_dangerous,
    })
}

pub fn export_runtime_trigger_rules(rules: &[OutputTriggerRule]) -> Result<String, RuntimeError> {
    validate_runtime_trigger_rules(rules)?;
    export_rules_json(rules).map_err(map_trigger_error)
}

pub fn rule_has_dangerous_action(rule: &OutputTriggerRule) -> bool {
    rule.actions.iter().any(|action| {
        matches!(
            action,
            OutputTriggerAction::SendText { .. } | OutputTriggerAction::RunLocalCommand { .. }
        )
    })
}

fn validate_runtime_trigger_rules(rules: &[OutputTriggerRule]) -> Result<(), RuntimeError> {
    if rules.len() > MAX_RUNTIME_TRIGGER_RULES {
        return Err(RuntimeError::InvalidArgument(format!(
            "终端触发器最多允许 {} 条规则",
            MAX_RUNTIME_TRIGGER_RULES
        )));
    }
    validate_trigger_rules(rules).map_err(map_trigger_error)
}

fn encode_terminal_triggers(
    rules: &[OutputTriggerRule],
    codec: &SecretCodec,
) -> Result<String, RuntimeError> {
    let plaintext = serde_json::to_string(&serde_json::json!({
        "version": STORED_TRIGGER_VERSION,
        "triggers": rules,
    }))
    .map_err(|_| RuntimeError::Internal("无法编码终端触发器配置".to_owned()))?;
    codec.encrypt(&plaintext).map_err(RuntimeError::from)
}

fn decode_terminal_triggers(
    extra: &BTreeMap<String, Value>,
    codec: &SecretCodec,
) -> Result<Vec<OutputTriggerRule>, RuntimeError> {
    let Some(value) = extra.get(TERMINAL_TRIGGERS_SETTING_KEY) else {
        return Ok(Vec::new());
    };
    let Some(encoded) = value.as_str() else {
        return Ok(Vec::new());
    };
    let plaintext = codec
        .decrypt(encoded)
        .map_err(|_| RuntimeError::InvalidArgument("终端触发器加密配置无法解密".to_owned()))?;
    let value: Value = serde_json::from_str(&plaintext)
        .map_err(|_| RuntimeError::InvalidArgument("终端触发器配置无法解码".to_owned()))?;
    let rules = if let Some(triggers) = value.get("triggers") {
        serde_json::from_value::<Vec<OutputTriggerRule>>(triggers.clone())
    } else if value.is_array() {
        serde_json::from_value::<Vec<OutputTriggerRule>>(value)
    } else {
        return Err(RuntimeError::InvalidArgument(
            "终端触发器配置结构无效".to_owned(),
        ));
    }
    .map_err(|_| RuntimeError::InvalidArgument("终端触发器配置无法解码".to_owned()))?;
    validate_runtime_trigger_rules(&rules)?;
    Ok(rules)
}

fn map_trigger_error(error: OutputTriggerError) -> RuntimeError {
    RuntimeError::InvalidArgument(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::RuntimePaths;
    use orbit_terminal::{OutputTriggerScope, import_rules_json};

    fn runtime() -> (tempfile::TempDir, NativeRuntime) {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        (temp, runtime)
    }

    fn rule(id: &str, pattern: &str, actions: Vec<OutputTriggerAction>) -> OutputTriggerRule {
        OutputTriggerRule {
            id: id.to_owned(),
            name: id.to_owned(),
            enabled: true,
            pattern: pattern.to_owned(),
            case_insensitive: false,
            actions,
            scope: OutputTriggerScope::default(),
            once: false,
            delay_ms: 0,
            cooldown_ms: 0,
        }
    }

    #[test]
    fn terminal_trigger_settings_encrypt_rules_and_hide_patterns_and_commands() {
        let (_temp, runtime) = runtime();
        let rules = vec![rule(
            "secret-rule",
            "token=[A-Z0-9]{12}",
            vec![
                OutputTriggerAction::Notify {
                    title: "令牌命中".to_owned(),
                    body: "$0".to_owned(),
                },
                OutputTriggerAction::RunLocalCommand {
                    command: "printf 'ultra-secret-command-marker'".to_owned(),
                },
            ],
        )];
        runtime
            .save_terminal_triggers_blocking(rules.clone())
            .expect("save");
        let settings = runtime.settings_blocking().expect("settings");
        let stored = settings
            .extra
            .get(TERMINAL_TRIGGERS_SETTING_KEY)
            .and_then(Value::as_str)
            .expect("encrypted value");
        assert!(!stored.contains("token=[A-Z0-9]"));
        assert!(!stored.contains("ultra-secret-command-marker"));
        assert!(
            !settings
                .extra
                .contains_key(TERMINAL_TRIGGERS_LEGACY_SETTING_KEY)
        );
        assert_eq!(
            runtime.load_terminal_triggers_blocking().expect("load"),
            rules
        );
    }

    #[test]
    fn terminal_trigger_settings_treat_missing_and_legacy_plaintext_as_empty() {
        let (_temp, runtime) = runtime();
        assert!(
            runtime
                .load_terminal_triggers_blocking()
                .expect("missing")
                .is_empty()
        );
        runtime
            .update_settings_blocking(|settings| {
                settings.extra.insert(
                    TERMINAL_TRIGGERS_LEGACY_SETTING_KEY.to_owned(),
                    serde_json::json!([{"pattern":"legacy"}]),
                );
                settings.extra.insert(
                    TERMINAL_TRIGGERS_SETTING_KEY.to_owned(),
                    serde_json::json!([{"pattern":"plaintext"}]),
                );
            })
            .expect("settings");
        assert!(
            runtime
                .load_terminal_triggers_blocking()
                .expect("legacy")
                .is_empty()
        );
    }

    #[test]
    fn terminal_trigger_import_disables_dangerous_actions_only() {
        let imported = parse_terminal_trigger_import(
            r#"{
                "version": 1,
                "triggers": [
                    {"id":"safe","name":"Safe","enabled":true,"pattern":"OK","actions":[{"type":"bell"}]},
                    {"id":"send","name":"Send","enabled":true,"pattern":"PROMPT","actions":[{"type":"sendText","text":"yes\r"}]},
                    {"id":"local","name":"Local","enabled":true,"pattern":"ERR","actions":[{"type":"runLocalCommand","command":"echo ok"}]},
                    {"id":"already-off","name":"Off","enabled":false,"pattern":"OFF","actions":[{"type":"runLocalCommand","command":"echo off"}]}
                ]
            }"#,
        )
        .expect("import");
        assert!(imported[0].enabled);
        assert!(!imported[1].enabled);
        assert!(!imported[2].enabled);
        assert!(!imported[3].enabled);
    }

    #[test]
    fn terminal_trigger_runtime_import_persists_and_disables_dangerous_rules() {
        let (_temp, runtime) = runtime();
        let rules = runtime
            .import_terminal_triggers_blocking(
                r#"[{"id":"danger","name":"Danger","enabled":true,"pattern":"X","actions":[{"type":"runLocalCommand","command":"rm -rf /tmp/never"}]}]"#,
            )
            .expect("import");
        assert_eq!(rules.len(), 1);
        assert!(!rules[0].enabled);
        assert_eq!(
            runtime.load_terminal_triggers_blocking().expect("load"),
            rules
        );
    }

    #[test]
    fn terminal_trigger_validation_rejects_invalid_regex_and_rule_counts() {
        let (_temp, runtime) = runtime();
        let invalid = vec![rule("bad", "(", vec![OutputTriggerAction::Bell])];
        let error = runtime
            .save_terminal_triggers_blocking(invalid)
            .expect_err("invalid regex");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        assert!(error.to_string().contains("regex"));

        let too_many = (0..=MAX_RUNTIME_TRIGGER_RULES)
            .map(|index| rule(&format!("r{index}"), "x", vec![OutputTriggerAction::Bell]))
            .collect::<Vec<_>>();
        let error = runtime
            .save_terminal_triggers_blocking(too_many)
            .expect_err("too many");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        assert!(error.to_string().contains("32"));
    }

    #[test]
    fn terminal_trigger_import_rejects_oversize_json_and_invalid_iterm_action() {
        assert!(parse_terminal_trigger_import(&" ".repeat(MAX_TRIGGER_IMPORT_BYTES + 1)).is_err());
        let error = parse_terminal_trigger_import(
            r#"[{"regex":"x","action":"OpenURL","parameter":"https://example.com"}]"#,
        )
        .expect_err("unsupported");
        assert!(error.to_string().contains("OpenURL"));
        assert!(
            import_rules_json(
                r#"[{"regex":"x","action":"OpenURL","parameter":"https://example.com"}]"#
            )
            .is_err()
        );
    }

    #[test]
    fn terminal_trigger_export_round_trips_without_runtime_credentials() {
        let (_temp, runtime) = runtime();
        let rules = vec![rule(
            "exported",
            "done",
            vec![OutputTriggerAction::SetTitle {
                title: "$0".to_owned(),
            }],
        )];
        runtime
            .save_terminal_triggers_blocking(rules.clone())
            .expect("save");
        let json = runtime.export_terminal_triggers_blocking().expect("export");
        assert!(!json.contains(TERMINAL_TRIGGERS_SETTING_KEY));
        assert_eq!(import_rules_json(&json).expect("parse export"), rules);
    }
}

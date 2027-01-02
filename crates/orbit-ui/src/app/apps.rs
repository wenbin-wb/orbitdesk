//! 应用中心：离线组件、签名信任、更新检查与脱敏审计。

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Component as PathComponent, Path, PathBuf};

use orbit_runtime::{
    COMPONENT_AUDIT_MAX_ENTRIES, COMPONENT_INDEX_FILE_NAME, COMPONENT_INDEX_MAX_BYTES,
    COMPONENT_TRUST_SCHEMA_VERSION, ComponentAuditEvent, ComponentAuditOperation,
    ComponentAuditOutcome, ComponentInstallOptions, ComponentInstallResult,
    ComponentInstalledRelease, ComponentManifestInfo, ComponentPackageFileInfo,
    ComponentPackageSource, ComponentRecoveryResult, ComponentSignatureInfo, ComponentStatusView,
    ComponentTrustPolicy, ComponentTrustRegistry, ComponentTrustRevocation, ComponentTrustedKey,
    ComponentUpdateCheck, ComponentUpdateStatus, ComponentValidationReport,
};
use serde_json::{Value, json};

use super::*;

const MAX_PATH_BYTES: usize = 4096;
const MAX_KEY_ID_BYTES: usize = 128;
const MAX_PUBLIC_KEY_BYTES: usize = 256;
const MAX_TRUST_ENCODING_BYTES: usize = 16;
const MAX_TRUST_NOTE_BYTES: usize = 512;
const MAX_TRUST_REASON_BYTES: usize = 512;
const MAX_TRUST_JSON_BYTES: usize = 1024 * 1024;
const MAX_INDEX_ENTRIES: usize = 2048;
const PREVIEW_PACKAGE_ID: &str = "com.orbitdesk.preview.package";
const PREVIEW_PACKAGE_NAME: &str = "示例本地组件";
const PREVIEW_DEFAULT_INDEX_PATH: &str = "/preview/components/index.json";

pub(super) struct AppsWorkbench {
    pub(super) preview: bool,
    pub(super) installed: Vec<ComponentStatusView>,
    pub(super) trust: ComponentTrustRegistry,
    pub(super) audit: Vec<ComponentAuditEvent>,
    pub(super) validation_report: Option<ComponentValidationReport>,
    pub(super) install_result: Option<ComponentInstallResult>,
    pub(super) update_checks: Vec<ComponentUpdateCheck>,
    pub(super) busy: bool,
    pub(super) error: Option<String>,
    pub(super) notice: Option<String>,
    pub(super) report_error: Option<String>,
    pub(super) update_error: Option<String>,
    pub(super) trust_error: Option<String>,
    pub(super) trust_notice: Option<String>,
    pub(super) audit_error: Option<String>,
    pub(super) audit_notice: Option<String>,
    pub(super) package_path: String,
    pub(super) index_path: String,
    pub(super) audit_export_path: String,
    pub(super) allow_untrusted: bool,
    pub(super) force: bool,
    pub(super) remove_confirm: Option<String>,
    pub(super) audit_clear_confirm: bool,
    pub(super) last_audit_export_json: Option<String>,
    pub(super) package_path_input: Option<Entity<InputState>>,
    pub(super) index_path_input: Option<Entity<InputState>>,
    pub(super) trust_id_input: Option<Entity<InputState>>,
    pub(super) trust_public_key_input: Option<Entity<InputState>>,
    pub(super) trust_encoding_input: Option<Entity<InputState>>,
    pub(super) trust_remark_input: Option<Entity<InputState>>,
    pub(super) trust_revoke_reason_input: Option<Entity<InputState>>,
    pub(super) trust_json_input: Option<Entity<TextareaState>>,
    pub(super) audit_export_path_input: Option<Entity<InputState>>,
}

impl fmt::Debug for AppsWorkbench {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AppsWorkbench")
            .field("preview", &self.preview)
            .field("installed", &self.installed)
            .field("trust_keys", &self.trust.keys.len())
            .field("trust_revocations", &self.trust.revocations.len())
            .field("audit_events", &self.audit.len())
            .field("update_checks", &self.update_checks.len())
            .field("busy", &self.busy)
            .finish_non_exhaustive()
    }
}

impl AppsWorkbench {
    pub(super) fn empty(preview: bool) -> Self {
        Self {
            preview,
            installed: Vec::new(),
            trust: ComponentTrustRegistry {
                schema_version: COMPONENT_TRUST_SCHEMA_VERSION,
                keys: Vec::new(),
                revocations: Vec::new(),
            },
            audit: Vec::new(),
            validation_report: None,
            install_result: None,
            update_checks: Vec::new(),
            busy: false,
            error: None,
            notice: None,
            report_error: None,
            update_error: None,
            trust_error: None,
            trust_notice: None,
            audit_error: None,
            audit_notice: None,
            package_path: String::new(),
            index_path: String::new(),
            audit_export_path: String::new(),
            allow_untrusted: false,
            force: false,
            remove_confirm: None,
            audit_clear_confirm: false,
            last_audit_export_json: None,
            package_path_input: None,
            index_path_input: None,
            trust_id_input: None,
            trust_public_key_input: None,
            trust_encoding_input: None,
            trust_remark_input: None,
            trust_revoke_reason_input: None,
            trust_json_input: None,
            audit_export_path_input: None,
        }
    }

    pub(super) fn preview() -> Self {
        let mut workbench = Self::empty(true);
        let now = unix_seconds();
        workbench.installed = preview_installed_components(now);
        workbench.trust = preview_trust_registry(now);
        workbench.audit = preview_audit_events(now);
        workbench.update_checks = preview_update_checks();
        workbench.index_path = PREVIEW_DEFAULT_INDEX_PATH.to_owned();
        workbench
    }

    pub(super) fn from_runtime(runtime: &NativeRuntime) -> Self {
        let mut workbench = Self::empty(false);
        workbench.index_path = runtime
            .paths()
            .data_dir
            .join("components")
            .join(COMPONENT_INDEX_FILE_NAME)
            .display()
            .to_string();
        if let Err(error) = workbench.reload_from_runtime(runtime) {
            workbench.error = Some(error);
        }
        workbench
    }

    pub(super) fn reload_from_runtime(&mut self, runtime: &NativeRuntime) -> Result<(), String> {
        let installed = runtime
            .list_components_blocking()
            .map_err(|error| format!("读取已安装组件失败 ({}): {error}", error.code()))?;
        let trust = runtime
            .component_trust_store_blocking()
            .map_err(|error| format!("读取信任注册表失败 ({}): {error}", error.code()))?;
        let audit = runtime
            .component_audit_blocking()
            .map_err(|error| format!("读取组件审计失败 ({}): {error}", error.code()))?;
        self.installed = installed;
        self.trust = trust;
        self.audit = audit;
        Ok(())
    }

    pub(super) fn reset_preview_data(&mut self) {
        let now = unix_seconds();
        self.installed = preview_installed_components(now);
        self.trust = preview_trust_registry(now);
        self.audit = preview_audit_events(now);
        self.update_checks = preview_update_checks();
        self.validation_report = None;
        self.install_result = None;
        self.report_error = None;
        self.update_error = None;
        self.trust_error = None;
        self.trust_notice = None;
        self.audit_error = None;
        self.audit_notice = None;
        self.remove_confirm = None;
        self.audit_clear_confirm = false;
        self.last_audit_export_json = None;
    }
}

impl OrbitShell {
    fn clear_apps_trust_add_inputs(&self, window: &mut Window, cx: &mut App) {
        for input in [
            self.apps.trust_id_input.as_ref(),
            self.apps.trust_public_key_input.as_ref(),
            self.apps.trust_encoding_input.as_ref(),
            self.apps.trust_remark_input.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
    }
}

fn apps_input_value(input: Option<&Entity<InputState>>, cx: &App) -> String {
    input
        .map(|input| input.read(cx).value().to_string())
        .unwrap_or_default()
}

fn apps_textarea_value(input: Option<&Entity<TextareaState>>, cx: &App) -> String {
    input
        .map(|input| input.read(cx).value().to_string())
        .unwrap_or_default()
}

fn preview_installed_components(now: u64) -> Vec<ComponentStatusView> {
    let notes_current = preview_release("com.orbitdesk.notes", "笔记增强包", "2.1.0", now - 9_000);
    let notes_previous =
        preview_release("com.orbitdesk.notes", "笔记增强包", "2.0.0", now - 86_400);
    let metrics_current = preview_release(
        "com.orbitdesk.metrics",
        "主机指标面板",
        "1.4.2",
        now - 43_200,
    );
    let snippets_current = preview_release(
        "com.orbitdesk.snippets",
        "快捷指令扩展",
        "1.0.0",
        now - 172_800,
    );
    let snippets_previous = preview_release(
        "com.orbitdesk.snippets",
        "快捷指令扩展",
        "0.9.0",
        now - 259_200,
    );
    vec![
        ComponentStatusView {
            component_id: "com.orbitdesk.notes".to_owned(),
            name: Some("笔记增强包".to_owned()),
            current: Some(notes_current),
            previous: Some(notes_previous),
            rollback_available: true,
        },
        ComponentStatusView {
            component_id: "com.orbitdesk.metrics".to_owned(),
            name: Some("主机指标面板".to_owned()),
            current: Some(metrics_current),
            previous: None,
            rollback_available: false,
        },
        ComponentStatusView {
            component_id: "com.orbitdesk.snippets".to_owned(),
            name: Some("快捷指令扩展".to_owned()),
            current: Some(snippets_current),
            previous: Some(snippets_previous),
            rollback_available: true,
        },
    ]
}

fn preview_manifest(id: &str, name: &str, version: &str) -> ComponentManifestInfo {
    ComponentManifestInfo {
        schema_version: 1,
        id: id.to_owned(),
        name: name.to_owned(),
        version: version.to_owned(),
        min_app_version: "0.1.0".to_owned(),
        entry: "bin/component.bin".to_owned(),
        description: "应用中心预览模式的内存示例组件包".to_owned(),
        files: vec![
            ComponentPackageFileInfo {
                path: "bin/component.bin".to_owned(),
                size: 4_096,
                sha256: "a".repeat(64),
            },
            ComponentPackageFileInfo {
                path: "assets/icon.svg".to_owned(),
                size: 1_024,
                sha256: "b".repeat(64),
            },
        ],
    }
}

fn preview_release_from_manifest(
    manifest: ComponentManifestInfo,
    installed_at: u64,
) -> ComponentInstalledRelease {
    ComponentInstalledRelease {
        generation: format!("preview-{}-{}", manifest.version, installed_at),
        installed_at,
        manifest,
        manifest_digest: "c".repeat(64),
    }
}

fn preview_release(
    id: &str,
    name: &str,
    version: &str,
    installed_at: u64,
) -> ComponentInstalledRelease {
    preview_release_from_manifest(preview_manifest(id, name, version), installed_at)
}

fn preview_trust_registry(now: u64) -> ComponentTrustRegistry {
    ComponentTrustRegistry {
        schema_version: COMPONENT_TRUST_SCHEMA_VERSION,
        keys: vec![
            ComponentTrustedKey {
                key_id: "release-2027".to_owned(),
                public_key: "11".repeat(32),
                public_key_encoding: "hex".to_owned(),
                note: Some("OrbitDesk 主发布密钥".to_owned()),
            },
            ComponentTrustedKey {
                key_id: "legacy-2026".to_owned(),
                public_key: "22".repeat(32),
                public_key_encoding: "hex".to_owned(),
                note: Some("已退役的 2026 签名密钥".to_owned()),
            },
        ],
        revocations: vec![ComponentTrustRevocation {
            key_id: "legacy-2026".to_owned(),
            revoked_at: now.saturating_sub(86_400),
            reason: Some("计划轮换".to_owned()),
        }],
    }
}

#[derive(Default)]
struct AuditFields<'a> {
    component_id: Option<&'a str>,
    version: Option<&'a str>,
    key_id: Option<&'a str>,
    error_code: Option<&'a str>,
    untrusted_override: bool,
}

fn audit_event_at(
    timestamp: u64,
    operation: ComponentAuditOperation,
    outcome: ComponentAuditOutcome,
    fields: AuditFields<'_>,
) -> ComponentAuditEvent {
    ComponentAuditEvent {
        timestamp,
        operation,
        outcome,
        component_id: fields.component_id.map(str::to_owned),
        version: fields.version.map(str::to_owned),
        key_id: fields.key_id.map(str::to_owned),
        error_code: fields.error_code.map(str::to_owned),
        untrusted_override: fields.untrusted_override,
    }
}

fn audit_event(
    operation: ComponentAuditOperation,
    outcome: ComponentAuditOutcome,
    component_id: Option<&str>,
    version: Option<&str>,
    key_id: Option<&str>,
    error_code: Option<&str>,
    untrusted_override: bool,
) -> ComponentAuditEvent {
    audit_event_at(
        unix_seconds(),
        operation,
        outcome,
        AuditFields {
            component_id,
            version,
            key_id,
            error_code,
            untrusted_override,
        },
    )
}

fn preview_audit_events(now: u64) -> Vec<ComponentAuditEvent> {
    vec![
        audit_event_at(
            now.saturating_sub(14_400),
            ComponentAuditOperation::TrustAdd,
            ComponentAuditOutcome::Success,
            AuditFields {
                key_id: Some("release-2027"),
                ..AuditFields::default()
            },
        ),
        audit_event_at(
            now.saturating_sub(10_800),
            ComponentAuditOperation::Install,
            ComponentAuditOutcome::Success,
            AuditFields {
                component_id: Some("com.orbitdesk.notes"),
                version: Some("2.1.0"),
                ..AuditFields::default()
            },
        ),
        audit_event_at(
            now.saturating_sub(7_200),
            ComponentAuditOperation::Install,
            ComponentAuditOutcome::Failure,
            AuditFields {
                component_id: Some("com.orbitdesk.unknown"),
                error_code: Some("SIGNATURE_UNKNOWN_KEY"),
                untrusted_override: true,
                ..AuditFields::default()
            },
        ),
        audit_event_at(
            now.saturating_sub(5_400),
            ComponentAuditOperation::Rollback,
            ComponentAuditOutcome::Success,
            AuditFields {
                component_id: Some("com.orbitdesk.snippets"),
                version: Some("0.9.0"),
                ..AuditFields::default()
            },
        ),
        audit_event_at(
            now.saturating_sub(3_600),
            ComponentAuditOperation::TrustRevoke,
            ComponentAuditOutcome::Success,
            AuditFields {
                key_id: Some("legacy-2026"),
                ..AuditFields::default()
            },
        ),
        audit_event_at(
            now.saturating_sub(1_800),
            ComponentAuditOperation::Remove,
            ComponentAuditOutcome::Success,
            AuditFields {
                component_id: Some("com.orbitdesk.preview.old"),
                version: Some("1.0.0"),
                ..AuditFields::default()
            },
        ),
    ]
}

fn preview_update_checks() -> Vec<ComponentUpdateCheck> {
    vec![
        ComponentUpdateCheck {
            component_id: "com.orbitdesk.metrics".to_owned(),
            name: Some("主机指标面板".to_owned()),
            installed_version: Some("1.4.2".to_owned()),
            candidate_version: "1.4.2".to_owned(),
            status: ComponentUpdateStatus::UpToDate,
        },
        ComponentUpdateCheck {
            component_id: "com.orbitdesk.notes".to_owned(),
            name: Some("笔记增强包".to_owned()),
            installed_version: Some("2.1.0".to_owned()),
            candidate_version: "2.2.0".to_owned(),
            status: ComponentUpdateStatus::UpdateAvailable,
        },
        ComponentUpdateCheck {
            component_id: "com.orbitdesk.snippets".to_owned(),
            name: Some("快捷指令扩展".to_owned()),
            installed_version: Some("1.0.0".to_owned()),
            candidate_version: "0.9.0".to_owned(),
            status: ComponentUpdateStatus::DowngradeRejected,
        },
        ComponentUpdateCheck {
            component_id: "com.orbitdesk.unknown".to_owned(),
            name: Some("尚未安装的示例组件".to_owned()),
            installed_version: None,
            candidate_version: "1.0.0".to_owned(),
            status: ComponentUpdateStatus::UnknownComponent,
        },
    ]
}

fn preview_candidate_manifest(
    installed: &[ComponentStatusView],
    _package_path: &Path,
) -> ComponentManifestInfo {
    let existing = installed
        .iter()
        .find(|status| status.component_id == PREVIEW_PACKAGE_ID);
    let version = existing
        .and_then(|status| status.current.as_ref())
        .map(|release| bump_patch_version(&release.manifest.version))
        .unwrap_or_else(|| "1.0.0".to_owned());
    let name = existing
        .and_then(|status| status.name.clone())
        .unwrap_or_else(|| PREVIEW_PACKAGE_NAME.to_owned());
    preview_manifest(PREVIEW_PACKAGE_ID, &name, &version)
}

fn bump_patch_version(version: &str) -> String {
    let mut parts = version.split('.');
    let (Some(major), Some(minor), Some(patch), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return "1.0.0".to_owned();
    };
    match (
        major.parse::<u64>(),
        minor.parse::<u64>(),
        patch.parse::<u64>(),
    ) {
        (Ok(major), Ok(minor), Ok(patch)) => {
            format!("{major}.{minor}.{}", patch.saturating_add(1))
        }
        _ => "1.0.0".to_owned(),
    }
}

fn preview_validation_report(
    manifest: ComponentManifestInfo,
    allow_untrusted: bool,
) -> ComponentValidationReport {
    let now = unix_seconds();
    let total_uncompressed_bytes = manifest.files.iter().map(|file| file.size).sum();
    let signature = (!allow_untrusted).then(|| ComponentSignatureInfo {
        key_id: "release-2027".to_owned(),
        issued_at: now.saturating_sub(3_600),
        expires_at: now.saturating_add(2_592_000),
    });
    ComponentValidationReport {
        valid: true,
        signature_required: !allow_untrusted,
        signature_verified: signature.is_some(),
        signature,
        manifest: Some(manifest),
        manifest_digest: Some("c".repeat(64)),
        file_count: 2,
        total_uncompressed_bytes,
        package_size_bytes: 2_048 + total_uncompressed_bytes,
        error_code: None,
        error_message: None,
    }
}

fn validation_report_summary(report: &ComponentValidationReport) -> String {
    let signature = if report.signature_verified {
        report
            .signature
            .as_ref()
            .map(|signature| format!("签名已验证（{}）", signature.key_id))
            .unwrap_or_else(|| "签名已验证".to_owned())
    } else if report.signature_required {
        "签名缺失或未验证".to_owned()
    } else {
        "未签名（允许开发包例外）".to_owned()
    };
    if let Some(manifest) = &report.manifest {
        format!(
            "{} {} · {} 个文件 · {} · {signature}",
            manifest.name,
            manifest.version,
            report.file_count,
            format_bytes(report.package_size_bytes)
        )
    } else {
        report
            .error_code
            .clone()
            .unwrap_or_else(|| "组件包未通过验证".to_owned())
    }
}

fn report_error_message(report: &ComponentValidationReport) -> Option<String> {
    if report.valid {
        return None;
    }
    let code = report
        .error_code
        .as_deref()
        .unwrap_or("COMPONENT_VALIDATION_FAILED");
    match report.error_message.as_deref() {
        Some(message) if !message.trim().is_empty() => {
            Some(format!("组件包验证失败（{code}）：{message}"))
        }
        _ => Some(format!("组件包验证失败（{code}）")),
    }
}

fn install_result_summary(result: &ComponentInstallResult) -> String {
    let name = result
        .status
        .name
        .as_deref()
        .unwrap_or(&result.status.component_id);
    let version = result
        .status
        .current
        .as_ref()
        .map(|release| release.manifest.version.as_str())
        .unwrap_or("未知版本");
    let override_note = if result.untrusted_override {
        "（已启用未签名开发包例外）"
    } else {
        ""
    };
    format!(
        "已安装组件 {name} {version}（{}）{override_note}",
        result.status.component_id
    )
}

fn recovery_result_total(result: &ComponentRecoveryResult) -> usize {
    result
        .staging_directories_removed
        .saturating_add(result.orphan_releases_removed)
        .saturating_add(result.trash_entries_removed)
        .saturating_add(result.orphan_components_removed)
        .saturating_add(result.temporary_state_files_removed)
}

fn component_trust_policy(allow_untrusted: bool) -> ComponentTrustPolicy {
    if allow_untrusted {
        ComponentTrustPolicy::allow_untrusted()
    } else {
        ComponentTrustPolicy::required()
    }
}

fn validate_absolute_path(label: &str, value: &str) -> Result<PathBuf, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{label}不能为空"));
    }
    if trimmed.len() > MAX_PATH_BYTES {
        return Err(format!("{label}超过 {MAX_PATH_BYTES} 字节上限"));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(format!("{label}不允许包含控制字符"));
    }
    if trimmed.ends_with('/') || trimmed.ends_with('\\') {
        return Err(format!("{label}必须指向具体文件，不能以路径分隔符结尾"));
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err(format!("{label}必须是绝对路径"));
    }
    if path
        .components()
        .any(|component| matches!(component, PathComponent::CurDir | PathComponent::ParentDir))
    {
        return Err(format!("{label}不允许包含 . 或 .. 路径段"));
    }
    if path.file_name().is_none() {
        return Err(format!("{label}必须指向具体文件"));
    }
    Ok(path)
}

fn validate_optional_text(
    label: &str,
    value: &str,
    max_bytes: usize,
) -> Result<Option<String>, String> {
    let trimmed = value.trim();
    if trimmed.chars().any(char::is_control) {
        return Err(format!("{label}不允许包含控制字符"));
    }
    if trimmed.len() > max_bytes {
        return Err(format!("{label}超过 {max_bytes} 字节上限"));
    }
    Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
}

struct TrustAddFields {
    key_id: String,
    public_key: String,
    encoding: &'static str,
    note: Option<String>,
}

fn validate_trust_add_fields(
    key_id_raw: &str,
    public_key_raw: &str,
    encoding_raw: &str,
    note_raw: &str,
) -> Result<TrustAddFields, String> {
    let key_id = validate_key_id_text(key_id_raw)?;
    let public_key = public_key_raw.trim();
    let encoding_raw = encoding_raw.trim();
    if encoding_raw.len() > MAX_TRUST_ENCODING_BYTES {
        return Err(format!(
            "公钥编码字段超过 {MAX_TRUST_ENCODING_BYTES} 字节上限"
        ));
    }
    if public_key.is_empty() {
        return Err("公钥不能为空".to_owned());
    }
    if public_key.len() > MAX_PUBLIC_KEY_BYTES {
        return Err(format!("公钥超过 {MAX_PUBLIC_KEY_BYTES} 字节上限"));
    }
    let compact_public_key = public_key
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    if compact_public_key.contains("PRIVATEKEY") {
        return Err("只接受 Ed25519 公钥，禁止粘贴私钥材料".to_owned());
    }
    if public_key
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err("公钥不允许包含空白或控制字符".to_owned());
    }
    let detected = detect_public_key_encoding(public_key)?;
    let encoding = match encoding_raw.to_ascii_lowercase().as_str() {
        "" | "auto" => detected,
        "hex" => {
            if detected != "hex" {
                return Err(format!(
                    "公钥编码标注为 hex，但内容实际为 {detected}（hex 必须是 64 位十六进制）"
                ));
            }
            "hex"
        }
        "base64" => {
            if detected != "base64" {
                return Err(format!(
                    "公钥编码标注为 base64，但内容实际为 {detected}（base64 必须符合标准编码形状）"
                ));
            }
            "base64"
        }
        _ => {
            return Err("公钥编码只支持留空自动识别、hex 或 base64".to_owned());
        }
    };
    let note = validate_optional_text("备注", note_raw, MAX_TRUST_NOTE_BYTES)?;
    Ok(TrustAddFields {
        key_id,
        public_key: public_key.to_owned(),
        encoding,
        note,
    })
}

fn validate_key_id_text(value: &str) -> Result<String, String> {
    let key_id = value.trim();
    if key_id.is_empty() {
        return Err("公钥 ID 不能为空".to_owned());
    }
    if key_id.len() > MAX_KEY_ID_BYTES {
        return Err(format!("公钥 ID 超过 {MAX_KEY_ID_BYTES} 字节上限"));
    }
    let mut bytes = key_id.bytes();
    let valid = bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        && !key_id.ends_with('.');
    if !valid {
        return Err("公钥 ID 必须以 ASCII 字母或数字开头，仅包含字母、数字、点、下划线和连字符，且不能以点结尾".to_owned());
    }
    Ok(key_id.to_owned())
}

fn detect_public_key_encoding(public_key: &str) -> Result<&'static str, String> {
    if public_key.len() == 64 && public_key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Ok("hex");
    }
    let bytes = public_key.as_bytes();
    let padding = bytes.iter().rev().take_while(|byte| **byte == b'=').count();
    let body = &bytes[..bytes.len().saturating_sub(padding)];
    let valid_base64 = (32..=128).contains(&bytes.len())
        && padding <= 2
        && !body.is_empty()
        && !body.contains(&b'=')
        && body
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'));
    if valid_base64 {
        return Ok("base64");
    }
    Err("公钥必须是 64 位 hex 或标准 base64 编码的 Ed25519 公钥".to_owned())
}

fn merge_preview_trust(
    existing: &ComponentTrustRegistry,
    json: &str,
) -> Result<ComponentTrustRegistry, String> {
    let imported: ComponentTrustRegistry =
        serde_json::from_str(json).map_err(|error| format!("TRUST_INVALID_JSON: {error}"))?;
    if imported.schema_version != COMPONENT_TRUST_SCHEMA_VERSION {
        return Err("TRUST_UNSUPPORTED_SCHEMA: 信任注册表 schema 版本不受支持".to_owned());
    }
    let mut next = existing.clone();
    for key in &imported.keys {
        let key_id = validate_key_id_text(&key.key_id)?;
        if next.keys.iter().any(|existing| existing.key_id == key_id) {
            return Err(format!("TRUST_DUPLICATE_KEY: 公钥 ID {key_id} 已存在"));
        }
        let detected = detect_public_key_encoding(&key.public_key)?;
        if key.public_key_encoding != detected {
            return Err(format!(
                "TRUST_INVALID_PUBLIC_KEY: 公钥 {key_id} 的编码字段与内容不匹配"
            ));
        }
        if let Some(note) = &key.note
            && (note.len() > MAX_TRUST_NOTE_BYTES || note.contains('\0'))
        {
            return Err(format!("TRUST_INVALID_JSON: 公钥 {key_id} 的备注无效"));
        }
        next.keys.push(key.clone());
    }
    for revocation in &imported.revocations {
        let key_id = validate_key_id_text(&revocation.key_id)?;
        if next
            .revocations
            .iter()
            .any(|existing| existing.key_id == key_id)
        {
            return Err(format!(
                "TRUST_DUPLICATE_REVOCATION: 公钥 {key_id} 已有吊销记录"
            ));
        }
        if let Some(reason) = &revocation.reason
            && (reason.len() > MAX_TRUST_REASON_BYTES || reason.contains('\0'))
        {
            return Err(format!("TRUST_INVALID_JSON: 公钥 {key_id} 的吊销原因无效"));
        }
        next.revocations.push(revocation.clone());
    }
    Ok(next)
}

fn build_audit_export_json(events: &[ComponentAuditEvent]) -> Result<String, serde_json::Error> {
    let sanitized = events
        .iter()
        .map(|event| {
            json!({
                "timestamp": event.timestamp,
                "operation": audit_operation_code(event.operation),
                "outcome": audit_outcome_code(event.outcome),
                "component_id": event.component_id.as_deref().and_then(|value| sanitize_audit_token(value, 128)),
                "version": event.version.as_deref().and_then(|value| sanitize_audit_token(value, 64)),
                "key_id": event.key_id.as_deref().and_then(|value| sanitize_audit_token(value, 128)),
                "error_code": event.error_code.as_deref().and_then(|value| sanitize_audit_token(value, 128)),
                "untrusted_override": event.untrusted_override,
            })
        })
        .collect::<Vec<_>>();
    serde_json::to_string_pretty(&json!({
        "schema_version": 1,
        "source": "orbitdesk-component-audit",
        "exported_at": unix_seconds(),
        "events": sanitized,
    }))
}

fn sanitize_audit_token(value: &str, max_chars: usize) -> Option<String> {
    let cleaned = value
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric()
                || matches!(character, '.' | '_' | '-' | ':' | '/' | '@' | '+' | ' ')
        })
        .take(max_chars)
        .collect::<String>();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn write_new_private_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("审计导出路径缺少父目录".to_owned());
    };
    let parent_metadata = fs::metadata(parent)
        .map_err(|error| format!("检查审计导出目录失败 ({}): {error}", parent.display()))?;
    if !parent_metadata.is_dir() {
        return Err(format!("审计导出目录不是普通目录：{}", parent.display()));
    }
    let mut file = match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(format!(
                "目标文件已存在，拒绝覆盖：{}（请选择新的导出路径）",
                path.display()
            ));
        }
        Err(error) => {
            return Err(format!(
                "创建审计导出文件失败 ({}): {error}",
                path.display()
            ));
        }
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    if let Err(error) = file
        .write_all(bytes)
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(format!(
            "写入审计导出文件失败 ({}): {error}",
            path.display()
        ));
    }
    Ok(())
}

fn read_index_manifests(path: &Path) -> Result<Vec<ComponentManifestInfo>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err("COMPONENT_INDEX_NOT_FOUND: 离线更新索引不存在".to_owned());
        }
        Err(error) => {
            return Err(format!(
                "读取离线更新索引失败 ({}): {error}",
                path.display()
            ));
        }
    };
    if metadata.file_type().is_symlink() {
        return Err("离线更新索引不允许符号链接".to_owned());
    }
    if !metadata.is_file() {
        return Err("离线更新索引不是普通文件".to_owned());
    }
    if metadata.len() > COMPONENT_INDEX_MAX_BYTES as u64 {
        return Err("COMPONENT_INDEX_TOO_LARGE: 离线更新索引超过 2 MiB 上限".to_owned());
    }
    let file = fs::File::open(path)
        .map_err(|error| format!("打开离线更新索引失败 ({}): {error}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(COMPONENT_INDEX_MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("读取离线更新索引失败 ({}): {error}", path.display()))?;
    if bytes.len() > COMPONENT_INDEX_MAX_BYTES {
        return Err("COMPONENT_INDEX_TOO_LARGE: 离线更新索引超过 2 MiB 上限".to_owned());
    }
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "COMPONENT_INDEX_INVALID_JSON: 离线更新索引不是有效 JSON".to_owned())?;
    let entries = match value {
        Value::Array(entries) => entries,
        Value::Object(object) => {
            if let Some(schema_version) = object.get("schema_version") {
                let Some(schema_version) = schema_version.as_u64() else {
                    return Err(
                        "COMPONENT_INDEX_INVALID_JSON: schema_version 必须是整数".to_owned()
                    );
                };
                if schema_version != 1 {
                    return Err(
                        "COMPONENT_INDEX_UNSUPPORTED_SCHEMA: 离线更新索引 schema 版本不受支持"
                            .to_owned(),
                    );
                }
            }
            match (object.get("components"), object.get("manifests")) {
                (Some(Value::Array(entries)), None) | (None, Some(Value::Array(entries))) => {
                    entries.clone()
                }
                _ => {
                    return Err(
                        "COMPONENT_INDEX_INVALID_JSON: 索引必须包含且仅包含 components 或 manifests 数组"
                            .to_owned(),
                    );
                }
            }
        }
        _ => {
            return Err("COMPONENT_INDEX_INVALID_JSON: 离线更新索引必须是数组或对象".to_owned());
        }
    };
    if entries.len() > MAX_INDEX_ENTRIES {
        return Err("COMPONENT_INDEX_TOO_MANY_ENTRIES: 离线更新索引条目过多".to_owned());
    }
    let mut manifests = Vec::with_capacity(entries.len());
    for entry in entries {
        let object = entry
            .as_object()
            .ok_or_else(|| "COMPONENT_INDEX_INVALID_JSON: 索引条目必须是对象".to_owned())?;
        let id = match (
            object.get("id").and_then(Value::as_str),
            object.get("component_id").and_then(Value::as_str),
        ) {
            (Some(id), None) | (None, Some(id)) => id,
            (Some(left), Some(right)) if left == right => left,
            _ => {
                return Err("COMPONENT_INDEX_INVALID_ID: 索引条目标识符无效或冲突".to_owned());
            }
        };
        let version = object
            .get("version")
            .and_then(Value::as_str)
            .ok_or_else(|| "COMPONENT_INDEX_INVALID_VERSION: 索引条目版本无效".to_owned())?;
        let name = match object.get("name") {
            Some(Value::String(name)) => {
                if name.trim().is_empty() || name.len() > 256 || name.chars().any(char::is_control)
                {
                    return Err("COMPONENT_INDEX_INVALID_NAME: 索引条目名称无效".to_owned());
                }
                name.clone()
            }
            Some(_) => return Err("COMPONENT_INDEX_INVALID_NAME: 索引条目名称无效".to_owned()),
            None => id.to_owned(),
        };
        manifests.push(ComponentManifestInfo {
            schema_version: 1,
            id: id.to_owned(),
            name,
            version: version.to_owned(),
            min_app_version: "0.0.0".to_owned(),
            entry: "component.bin".to_owned(),
            description: "离线更新索引条目".to_owned(),
            files: vec![ComponentPackageFileInfo {
                path: "component.bin".to_owned(),
                size: 0,
                sha256: "0".repeat(64),
            }],
        });
    }
    Ok(manifests)
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn format_unix_utc(timestamp: u64) -> String {
    let days = i64::try_from(timestamp / 86_400).unwrap_or(i64::MAX);
    let seconds = timestamp % 86_400;
    let shifted = days.saturating_add(719_468);
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    let hour = seconds / 3_600;
    let minute = (seconds % 3_600) / 60;
    let second = seconds % 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

fn audit_operation_label(operation: ComponentAuditOperation) -> &'static str {
    match operation {
        ComponentAuditOperation::Install => "安装",
        ComponentAuditOperation::Rollback => "回滚",
        ComponentAuditOperation::Remove => "移除",
        ComponentAuditOperation::TrustAdd => "添加信任",
        ComponentAuditOperation::TrustRevoke => "吊销信任",
        ComponentAuditOperation::TrustRemove => "移除信任",
        ComponentAuditOperation::TrustImport => "导入信任",
        ComponentAuditOperation::Recover => "恢复清理",
    }
}

fn audit_operation_code(operation: ComponentAuditOperation) -> &'static str {
    match operation {
        ComponentAuditOperation::Install => "install",
        ComponentAuditOperation::Rollback => "rollback",
        ComponentAuditOperation::Remove => "remove",
        ComponentAuditOperation::TrustAdd => "trust_add",
        ComponentAuditOperation::TrustRevoke => "trust_revoke",
        ComponentAuditOperation::TrustRemove => "trust_remove",
        ComponentAuditOperation::TrustImport => "trust_import",
        ComponentAuditOperation::Recover => "recover",
    }
}

fn audit_outcome_label(outcome: ComponentAuditOutcome) -> &'static str {
    match outcome {
        ComponentAuditOutcome::Success => "成功",
        ComponentAuditOutcome::Failure => "失败",
    }
}

fn audit_outcome_code(outcome: ComponentAuditOutcome) -> &'static str {
    match outcome {
        ComponentAuditOutcome::Success => "success",
        ComponentAuditOutcome::Failure => "failure",
    }
}

fn update_status_code(status: ComponentUpdateStatus) -> &'static str {
    match status {
        ComponentUpdateStatus::UpdateAvailable => "update_available",
        ComponentUpdateStatus::UpToDate => "up_to_date",
        ComponentUpdateStatus::UnknownComponent => "unknown_component",
        ComponentUpdateStatus::DowngradeRejected => "downgrade_rejected",
    }
}

fn update_status_label(status: ComponentUpdateStatus) -> &'static str {
    match status {
        ComponentUpdateStatus::UpdateAvailable => "可更新",
        ComponentUpdateStatus::UpToDate => "已是最新",
        ComponentUpdateStatus::UnknownComponent => "未安装组件",
        ComponentUpdateStatus::DowngradeRejected => "拒绝降级",
    }
}

fn update_status_tone(status: ComponentUpdateStatus) -> Hsla {
    match status {
        ComponentUpdateStatus::UpdateAvailable => theme::success(),
        ComponentUpdateStatus::UpToDate => theme::text_muted(),
        ComponentUpdateStatus::UnknownComponent => theme::warning(),
        ComponentUpdateStatus::DowngradeRejected => theme::danger(),
    }
}

impl OrbitShell {
    pub(super) fn apps_view(&self, cx: &mut Context<Self>) -> AnyElement {
        if !self.apps.preview && !self.is_runtime_open() {
            return v_flex()
                .id("apps-view")
                .flex_1()
                .min_w(px(0.))
                .min_h_0()
                .h_full()
                .p(px(20.))
                .bg(theme::canvas())
                .child(
                    v_flex()
                        .id("apps-gate")
                        .flex_1()
                        .min_h_0()
                        .child(gate_panel_tinted(
                            IconName::Lock,
                            theme::warning(),
                            "应用中心已锁定",
                            "解锁本地工作区后才能读取组件、信任注册表与审计记录；锁定状态不会写入任何文件。",
                        ))
                        .test_support(),
                )
                .test_support()
                .into_any_element();
        }

        let installed_count = self.apps.installed.len();
        let rollback_count = self
            .apps
            .installed
            .iter()
            .filter(|component| component.rollback_available)
            .count();
        let key_count = self.apps.trust.keys.len();
        let revoked_count = self.apps.trust.revocations.len();
        let audit_count = self.apps.audit.len();
        let busy = self.apps.busy;

        let header = h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(11.))
            .child(icon_tile(IconName::Package, theme::blue(), 38.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child("应用中心"),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text_muted())
                            .child(
                                "离线组件验证与事务安装、Ed25519 签名信任、离线更新检查及脱敏审计",
                            ),
                    ),
            )
            .child(apps_mode_badge(self.apps.preview))
            .child(
                Button::new("components-recover")
                    .secondary()
                    .h(px(30.))
                    .px(px(10.))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.apps_recover_components(cx)))
                    .label("恢复清理"),
            )
            .child(
                Button::new("apps-refresh")
                    .secondary()
                    .h(px(30.))
                    .px(px(10.))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_apps(cx)))
                    .label("刷新"),
            );

        let mut content = v_flex()
            .w_full()
            .gap(px(12.))
            .px(px(20.))
            .pt(px(16.))
            .pb(px(24.))
            .child(header)
            .child(
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .child(apps_stat(
                        "installed",
                        "已安装",
                        installed_count,
                        theme::blue(),
                    ))
                    .child(apps_stat(
                        "rollback",
                        "可回滚",
                        rollback_count,
                        theme::success(),
                    ))
                    .child(apps_stat("trust", "信任 key", key_count, theme::violet()))
                    .child(apps_stat("audit", "审计", audit_count, theme::warning())),
            );

        if self.apps.preview {
            content = content.child(
                div()
                    .id("apps-preview-banner")
                    .w_full()
                    .child(notice_banner(
                        theme::warning(),
                        IconName::Info,
                        "预览模式：已安装组件、信任 key、更新结果与审计均为内存示例；所有按钮只模拟变化，不写盘、不访问网络。",
                    ))
                    .test_support(),
            );
        }
        if let Some(error) = self.apps.error.clone() {
            content = content.child(
                div()
                    .id("apps-error")
                    .w_full()
                    .child(notice_banner(theme::danger(), IconName::CircleAlert, error))
                    .test_support(),
            );
        }
        if let Some(notice) = self.apps.notice.clone() {
            content = content.child(
                div()
                    .id("apps-notice")
                    .w_full()
                    .child(notice_banner(
                        theme::success(),
                        IconName::CircleCheck,
                        notice,
                    ))
                    .test_support(),
            );
        }

        content = content
            .child(self.apps_installed_panel(cx))
            .child(self.apps_package_panel(cx))
            .child(self.apps_updates_panel(cx))
            .child(self.apps_trust_panel(key_count, revoked_count, cx))
            .child(self.apps_audit_panel(cx));

        v_flex()
            .id("apps-view")
            .flex_1()
            .min_w(px(0.))
            .min_h_0()
            .h_full()
            .overflow_y_scroll()
            .bg(theme::canvas())
            .child(content)
            .test_support()
            .into_any_element()
    }

    fn apps_installed_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut list = v_flex()
            .id("components-list")
            .w_full()
            .gap(px(8.))
            .test_support();
        if self.apps.installed.is_empty() {
            list = list.child(apps_empty_state(
                "components-empty",
                IconName::PackageOpen,
                "尚未安装离线组件",
                "选择本地组件包进行只读验证；验证通过后再执行事务安装。",
            ));
        } else {
            for component in &self.apps.installed {
                list = list.child(self.apps_component_row(component, cx));
            }
        }
        apps_panel(
            IconName::PackageOpen,
            theme::blue(),
            "已安装组件",
            format!(
                "{} 个组件 · 事务安装、升级、回滚与确认移除",
                self.apps.installed.len()
            ),
            Some(self.apps.installed.len().to_string()),
            list.into_any_element(),
        )
    }

    fn apps_component_row(
        &self,
        component: &ComponentStatusView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = component.component_id.clone();
        let name = component
            .name
            .clone()
            .unwrap_or_else(|| component.component_id.clone());
        let current = component
            .current
            .as_ref()
            .map(|release| release.manifest.version.clone());
        let previous = component
            .previous
            .as_ref()
            .map(|release| release.manifest.version.clone());
        let installed_at = component
            .current
            .as_ref()
            .map(|release| format_unix_utc(release.installed_at));
        let confirming = self.apps.remove_confirm.as_deref() == Some(id.as_str());
        let rollback_id = id.clone();
        let remove_id = id.clone();
        let confirm_id = id.clone();
        let cancel_id = id.clone();

        let mut row = v_flex()
            .id(format!("component-row-{id}"))
            .w_full()
            .gap(px(8.))
            .p(px(11.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface_inset().opacity(0.58))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(9.))
                    .child(icon_tile(IconName::Package, theme::blue(), 30.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child(name.clone()),
                                    )
                                    .child(apps_tag(
                                        if component.rollback_available {
                                            "可回滚"
                                        } else {
                                            "已安装"
                                        },
                                        if component.rollback_available {
                                            theme::success()
                                        } else {
                                            theme::text_muted()
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_faint())
                                    .child(format!("组件 ID · {id}")),
                            ),
                    )
                    .child(
                        Button::new(format!("component-rollback-{id}"))
                            .secondary()
                            .h(px(28.))
                            .px(px(9.))
                            .disabled(self.apps.busy || !component.rollback_available)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.apps_rollback_component(rollback_id.clone(), cx);
                            }))
                            .label("回滚"),
                    )
                    .child(
                        Button::new(format!("component-remove-{id}"))
                            .ghost()
                            .h(px(28.))
                            .px(px(9.))
                            .disabled(self.apps.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.apps_request_remove(remove_id.clone(), cx);
                            }))
                            .label("移除"),
                    ),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(apps_meta_chip(
                        "当前版本",
                        current.as_deref().unwrap_or("—"),
                    ))
                    .child(apps_meta_chip(
                        "上一版本",
                        previous.as_deref().unwrap_or("—"),
                    ))
                    .child(apps_meta_chip(
                        "状态",
                        if component.rollback_available {
                            "可回滚"
                        } else {
                            "当前版本运行中"
                        },
                    ))
                    .when_some(installed_at, |this, time| {
                        this.child(apps_meta_chip("安装时间", &time))
                    }),
            );
        if confirming {
            row = row.child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .p(px(8.))
                    .rounded(px(8.))
                    .bg(theme::danger().opacity(0.08))
                    .border_1()
                    .border_color(theme::danger().opacity(0.24))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(10.5))
                            .text_color(theme::danger())
                            .child(format!(
                                "确认从本地工作区移除 {name}？当前与上一版本都会进入事务删除流程。"
                            )),
                    )
                    .child(
                        Button::new(format!("component-remove-confirm-{confirm_id}"))
                            .danger()
                            .h(px(27.))
                            .px(px(9.))
                            .disabled(self.apps.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.apps_confirm_remove(confirm_id.clone(), cx);
                            }))
                            .label("确认移除"),
                    )
                    .child(
                        Button::new(format!("component-remove-cancel-{cancel_id}"))
                            .ghost()
                            .h(px(27.))
                            .px(px(9.))
                            .disabled(self.apps.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.apps_cancel_remove(cx);
                            }))
                            .label("取消"),
                    ),
            );
        }
        row.test_support().into_any_element()
    }

    fn apps_package_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.apps.busy;
        let mut body = v_flex().w_full().gap(px(10.)).child(
            v_flex()
                .gap(px(5.))
                .child(apps_field_label(
                    "组件包绝对路径",
                    "本地 .zip 文件；只读验证不会创建目录、写入锁或审计",
                ))
                .child(apps_input_element(
                    self.apps.package_path_input.as_ref(),
                    "component-package-path",
                )),
        );
        body = body.child(
            h_flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    Button::new("component-validate")
                        .secondary()
                        .h(px(30.))
                        .px(px(11.))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.apps_validate_package(cx)))
                        .label("只读验证"),
                )
                .child(
                    Button::new("component-install")
                        .primary()
                        .h(px(30.))
                        .px(px(12.))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.apps_install_package(cx)))
                        .label("验证并安装"),
                )
                .child(apps_toggle_button(
                    "component-allow-untrusted",
                    if self.apps.allow_untrusted {
                        "允许未签名开发包：开"
                    } else {
                        "允许未签名开发包：关"
                    },
                    self.apps.allow_untrusted,
                    busy,
                    cx.listener(|this, _, _, cx| this.apps_toggle_untrusted(cx)),
                ))
                .child(apps_toggle_button(
                    "component-force",
                    if self.apps.force {
                        "强制版本策略：开"
                    } else {
                        "强制版本策略：关"
                    },
                    self.apps.force,
                    busy,
                    cx.listener(|this, _, _, cx| this.apps_toggle_force(cx)),
                ))
                .when(busy, |this| {
                    this.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::warning())
                            .child("组件操作进行中…"),
                    )
                }),
        );
        body = body
            .child(notice_banner(
                theme::warning(),
                IconName::ShieldAlert,
                "「允许未签名开发包」只对缺少 signature.json 的开发包生效；已有签名仍严格校验签名、有效期与吊销状态。",
            ))
            .child(notice_banner(
                theme::accent(),
                IconName::Info,
                "「强制版本策略」只放宽同版本或降级限制，绝不绕过签名、清单或文件哈希校验。",
            ));
        if let Some(error) = self.apps.report_error.clone() {
            body = body.child(
                div()
                    .id("component-report-error")
                    .w_full()
                    .child(notice_banner(theme::danger(), IconName::CircleAlert, error))
                    .test_support(),
            );
        }
        if let Some(report_card) = self.apps_report_card(cx) {
            body = body.child(report_card);
        }
        apps_panel(
            IconName::PackageOpen,
            theme::success(),
            "包验证与安装",
            "先进行只读验证，再执行带文件锁、staging 与原子切换的事务安装",
            None,
            body.into_any_element(),
        )
    }

    fn apps_report_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.apps.validation_report.is_none() && self.apps.install_result.is_none() {
            return None;
        }
        let mono = cx.theme().mono_font_family.clone();
        let mut card = v_flex()
            .id("component-report")
            .w_full()
            .gap(px(9.))
            .p(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::surface_raised().opacity(0.56));
        if let Some(report) = &self.apps.validation_report {
            let tone = if report.valid {
                theme::success()
            } else {
                theme::danger()
            };
            card = card.child(
                h_flex()
                    .items_center()
                    .gap(px(7.))
                    .child(apps_tag(
                        if report.valid {
                            "验证通过"
                        } else {
                            "验证失败"
                        },
                        tone,
                    ))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_muted())
                            .child(if report.signature_verified {
                                "manifest、文件哈希与 Ed25519 签名均通过校验"
                            } else if report.signature_required {
                                "未验证到有效签名"
                            } else {
                                "未签名开发包：已显式启用允许未签名例外"
                            }),
                    ),
            );
            if let Some(manifest) = &report.manifest {
                card = card
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(apps_meta_chip("名称", &manifest.name))
                            .child(apps_meta_chip("组件 ID", &manifest.id))
                            .child(apps_meta_chip("版本", &manifest.version))
                            .child(apps_meta_chip("最低应用版本", &manifest.min_app_version))
                            .child(apps_meta_chip("入口", &manifest.entry)),
                    )
                    .when(!manifest.description.trim().is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme::text_muted())
                                .child(manifest.description.clone()),
                        )
                    });
            }
            card = card.child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(apps_meta_chip("文件数", &report.file_count.to_string()))
                    .child(apps_meta_chip(
                        "解压后大小",
                        &format_bytes(report.total_uncompressed_bytes),
                    ))
                    .child(apps_meta_chip(
                        "包大小",
                        &format_bytes(report.package_size_bytes),
                    ))
                    .child(apps_meta_chip(
                        "签名要求",
                        if report.signature_required {
                            "必须签名"
                        } else {
                            "允许缺少 signature.json"
                        },
                    ))
                    .child(apps_meta_chip(
                        "签名结果",
                        match &report.signature {
                            Some(_) => {
                                if report.signature_verified {
                                    "已验证"
                                } else {
                                    "未通过"
                                }
                            }
                            None => "未签名",
                        },
                    )),
            );
            if let Some(signature) = &report.signature {
                card = card.child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(apps_meta_chip("签名 key", &signature.key_id))
                        .child(apps_meta_chip(
                            "签发时间",
                            &format_unix_utc(signature.issued_at),
                        ))
                        .child(apps_meta_chip(
                            "过期时间",
                            &format_unix_utc(signature.expires_at),
                        )),
                );
            }
            if let Some(digest) = &report.manifest_digest {
                card = card.child(
                    div()
                        .font_family(mono.clone())
                        .text_size(px(9.5))
                        .text_color(theme::text_faint())
                        .child(format!("manifest SHA-256 · {digest}")),
                );
            }
            if let Some(manifest) = &report.manifest
                && !manifest.files.is_empty()
            {
                let mut files = v_flex()
                    .id("component-report-files")
                    .gap(px(4.))
                    .p(px(8.))
                    .rounded(px(8.))
                    .bg(theme::surface_inset().opacity(0.7))
                    .test_support();
                for (index, file) in manifest.files.iter().take(8).enumerate() {
                    files = files.child(
                        h_flex()
                            .id(format!("component-report-file-{index}"))
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .font_family(mono.clone())
                                    .text_size(px(9.5))
                                    .text_color(theme::text_body())
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(file.path.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child(format_bytes(file.size)),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(9.))
                                    .text_color(theme::text_faint())
                                    .child(short_hash(&file.sha256)),
                            )
                            .test_support(),
                    );
                }
                if manifest.files.len() > 8 {
                    files = files.child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child(format!(
                                "另有 {} 个文件未在此展开",
                                manifest.files.len() - 8
                            )),
                    );
                }
                card = card.child(files);
            }
            if !report.valid {
                card = card.child(div().text_size(px(10.5)).text_color(theme::danger()).child(
                    format!(
                            "{} · {}",
                            report.error_code.as_deref().unwrap_or("COMPONENT_VALIDATION_FAILED"),
                            report.error_message.as_deref().unwrap_or("组件包未通过验证")
                        ),
                ));
            }
        }
        if let Some(result) = &self.apps.install_result {
            let status = &result.status;
            let current = status
                .current
                .as_ref()
                .map(|release| release.manifest.version.clone());
            let previous = status
                .previous
                .as_ref()
                .map(|release| release.manifest.version.clone());
            card = card.child(
                v_flex()
                    .gap(px(6.))
                    .pt(px(4.))
                    .border_t_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(7.))
                            .child(apps_tag("安装事务已提交", theme::success()))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_muted())
                                    .child(if result.untrusted_override {
                                        "已记录 untrusted_override；签名存在时仍经过严格校验"
                                    } else {
                                        "所有文件校验、签名策略与版本策略均已通过"
                                    }),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(apps_meta_chip("组件 ID", &status.component_id))
                            .child(apps_meta_chip(
                                "名称",
                                status.name.as_deref().unwrap_or("—"),
                            ))
                            .child(apps_meta_chip(
                                "当前版本",
                                current.as_deref().unwrap_or("—"),
                            ))
                            .child(apps_meta_chip(
                                "上一版本",
                                previous.as_deref().unwrap_or("—"),
                            ))
                            .child(apps_meta_chip(
                                "回滚可用",
                                if status.rollback_available {
                                    "是"
                                } else {
                                    "否"
                                },
                            )),
                    ),
            );
        }
        Some(card.test_support().into_any_element())
    }

    fn apps_updates_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.apps.busy;
        let mut body = v_flex().w_full().gap(px(10.)).child(
            v_flex()
                .gap(px(5.))
                .child(apps_field_label(
                    "离线更新索引绝对路径",
                    "支持数组或 { schema_version, components | manifests }；仅读取本机文件，不访问网络、不自动安装",
                ))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .child(apps_input_element(
                                    self.apps.index_path_input.as_ref(),
                                    "components-index-path",
                                )),
                        )
                        .child(
                            Button::new("components-check-updates")
                                .secondary()
                                .h(px(30.))
                                .px(px(11.))
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| this.apps_check_updates(cx)))
                                .label("检查更新"),
                        ),
                ),
        );
        if let Some(error) = self.apps.update_error.clone() {
            body = body.child(
                div()
                    .id("components-update-error")
                    .w_full()
                    .child(notice_banner(theme::danger(), IconName::CircleAlert, error))
                    .test_support(),
            );
        }
        let mut list = v_flex()
            .id("components-update-list")
            .w_full()
            .gap(px(6.))
            .test_support();
        if self.apps.update_checks.is_empty() {
            list = list.child(apps_empty_state(
                "components-update-empty",
                IconName::RotateCcw,
                "尚未生成更新检查结果",
                "填写离线索引路径后点击「检查更新」；结果只反映本地清单与已安装版本的比较。",
            ));
        } else {
            for (index, check) in self.apps.update_checks.iter().enumerate() {
                list = list.child(self.apps_update_row(index, check));
            }
        }
        body = body.child(list);
        apps_panel(
            IconName::RotateCcw,
            theme::accent(),
            "离线更新检查",
            "比较已安装版本与离线索引：update_available / up_to_date / unknown_component / downgrade_rejected",
            Some(self.apps.update_checks.len().to_string()),
            body.into_any_element(),
        )
    }

    fn apps_update_row(&self, index: usize, check: &ComponentUpdateCheck) -> AnyElement {
        let tone = update_status_tone(check.status);
        let name = check
            .name
            .clone()
            .unwrap_or_else(|| check.component_id.clone());
        h_flex()
            .id(format!("components-update-row-{index}"))
            .w_full()
            .items_center()
            .gap(px(10.))
            .p(px(10.))
            .rounded(px(9.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface_inset().opacity(0.58))
            .child(icon_tile(IconName::RotateCcw, tone, 28.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(7.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child(name),
                            )
                            .child(apps_tag(update_status_label(check.status), tone)),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child(format!("组件 ID · {}", check.component_id)),
                    ),
            )
            .child(apps_meta_chip(
                "已安装",
                check.installed_version.as_deref().unwrap_or("—"),
            ))
            .child(apps_meta_chip("候选版本", &check.candidate_version))
            .child(
                div()
                    .px(px(7.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .bg(tone.opacity(0.09))
                    .text_size(px(9.5))
                    .text_color(tone)
                    .child(update_status_code(check.status)),
            )
            .test_support()
            .into_any_element()
    }

    fn apps_trust_panel(
        &self,
        key_count: usize,
        revoked_count: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.apps.busy;
        let mut body = v_flex().w_full().gap(px(10.));
        if let Some(error) = self.apps.trust_error.clone() {
            body = body.child(
                div()
                    .id("component-trust-error")
                    .w_full()
                    .child(notice_banner(theme::danger(), IconName::CircleAlert, error))
                    .test_support(),
            );
        }
        if let Some(notice) = self.apps.trust_notice.clone() {
            body = body.child(
                div()
                    .id("component-trust-notice")
                    .w_full()
                    .child(notice_banner(
                        theme::success(),
                        IconName::CircleCheck,
                        notice,
                    ))
                    .test_support(),
            );
        }
        let mut list = v_flex()
            .id("component-trust-list")
            .w_full()
            .gap(px(7.))
            .test_support();
        if self.apps.trust.keys.is_empty() {
            list = list.child(apps_empty_state(
                "component-trust-empty",
                IconName::KeyRound,
                "信任注册表为空",
                "添加 Ed25519 公钥或导入信任注册表 JSON 后，才能严格验证签名组件包。",
            ));
        } else {
            for key in &self.apps.trust.keys {
                list = list.child(self.apps_trust_row(key, cx));
            }
        }
        body = body.child(list);
        body = body.child(
            v_flex()
                .w_full()
                .gap(px(8.))
                .p(px(11.))
                .rounded(px(10.))
                .border_1()
                .border_color(theme::hairline_soft())
                .bg(theme::surface_inset().opacity(0.48))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_semibold()
                        .text_color(theme::text_body())
                        .child("添加信任公钥"),
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(150.))
                                .child(apps_field(
                                    "公钥 ID",
                                    "最多 128 字节",
                                    apps_input_element(
                                        self.apps.trust_id_input.as_ref(),
                                        "component-trust-id",
                                    ),
                                )),
                        )
                        .child(
                            div()
                                .w(px(170.))
                                .child(apps_field(
                                    "编码",
                                    "留空自动识别",
                                    apps_input_element(
                                        self.apps.trust_encoding_input.as_ref(),
                                        "component-trust-encoding",
                                    ),
                                )),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.))
                                .child(apps_field(
                                    "备注",
                                    "最多 512 字节",
                                    apps_input_element(
                                        self.apps.trust_remark_input.as_ref(),
                                        "component-trust-remark",
                                    ),
                                )),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .child(apps_input_element(
                                    self.apps.trust_public_key_input.as_ref(),
                                    "component-trust-public-key",
                                )),
                        )
                        .child(
                            Button::new("component-trust-add")
                                .primary()
                                .h(px(30.))
                                .px(px(11.))
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.apps_add_trust(window, cx);
                                }))
                                .label("添加公钥"),
                        ),
                )
                .child(
                    div()
                        .text_size(px(9.8))
                        .text_color(theme::text_faint())
                        .child("只接受公钥材料，私钥或 PRIVATE KEY 文本会被拒绝；添加后输入框立即清空。"),
                ),
        );
        body = body.child(v_flex().w_full().gap(px(6.)).child(apps_field(
            "吊销原因（应用于上方各行的「吊销」按钮）",
            "可选；最多 512 字节，与 key ID 一起写入注册表和审计",
            apps_input_element(
                self.apps.trust_revoke_reason_input.as_ref(),
                "component-trust-revoke-reason",
            ),
        )));
        body = body.child(
            v_flex()
                .w_full()
                .gap(px(7.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_semibold()
                        .text_color(theme::text_body())
                        .child("导入 / 导出 JSON"),
                )
                .child(
                    div()
                        .id("components-trust-json")
                        .w_full()
                        .when_some(self.apps.trust_json_input.as_ref(), |this, input| {
                            this.child(
                                Textarea::new(input)
                                    .accessibility_id("components-trust-json")
                                    .w_full()
                                    .max_h(px(130.)),
                            )
                        })
                        .test_support(),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            Button::new("component-trust-import")
                                .secondary()
                                .h(px(29.))
                                .px(px(10.))
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.apps_import_trust(window, cx);
                                }))
                                .label("导入 JSON"),
                        )
                        .child(
                            Button::new("component-trust-export")
                                .secondary()
                                .h(px(29.))
                                .px(px(10.))
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.apps_export_trust(window, cx);
                                }))
                                .label("导出 JSON"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(9.8))
                                .text_color(theme::text_faint())
                                .child("导出只包含公钥与吊销元数据，并同步复制到剪贴板；导入最多 1 MiB。"),
                        ),
                ),
        );
        apps_panel(
            IconName::ShieldCheck,
            theme::violet(),
            "签名信任注册表",
            format!(
                "{key_count} 个公钥 · {revoked_count} 条吊销记录 · 有效签名还须满足 issued_at/expires_at 时间窗"
            ),
            Some(format!("{key_count}")),
            body.into_any_element(),
        )
    }

    fn apps_trust_row(&self, key: &ComponentTrustedKey, cx: &mut Context<Self>) -> AnyElement {
        let key_id = key.key_id.clone();
        let revocation = self
            .apps
            .trust
            .revocations
            .iter()
            .find(|revocation| revocation.key_id == key.key_id);
        let revoked = revocation.is_some();
        let tone = if revoked {
            theme::danger()
        } else {
            theme::success()
        };
        let revoke_id = key_id.clone();
        let remove_id = key_id.clone();
        let note = key.note.as_deref().unwrap_or("无备注");
        let status = match revocation {
            Some(revocation) => format!(
                "已吊销 · {} · 原因：{}",
                format_unix_utc(revocation.revoked_at),
                revocation.reason.as_deref().unwrap_or("未填写")
            ),
            None => "有效 · 过期状态：密钥本身无独立过期，由签名 issued_at / expires_at 严格约束"
                .to_owned(),
        };
        h_flex()
            .id(format!("component-trust-row-{key_id}"))
            .w_full()
            .items_center()
            .gap(px(10.))
            .p(px(10.))
            .rounded(px(9.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface_inset().opacity(0.58))
            .child(icon_tile(IconName::KeyRound, tone, 28.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(7.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child(key_id.clone()),
                            )
                            .child(apps_tag(if revoked { "已吊销" } else { "有效" }, tone))
                            .child(apps_tag(
                                format!("编码 · {}", key.public_key_encoding),
                                theme::text_muted(),
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_muted())
                            .child(format!(
                                "备注 · {note} · 公钥 {}",
                                mask_public_key(&key.public_key)
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(9.8))
                            .text_color(if revoked {
                                theme::danger()
                            } else {
                                theme::text_faint()
                            })
                            .child(status),
                    ),
            )
            .child(
                Button::new(format!("component-trust-revoke-{key_id}"))
                    .secondary()
                    .h(px(28.))
                    .px(px(9.))
                    .disabled(self.apps.busy || revoked)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apps_revoke_trust(revoke_id.clone(), cx);
                    }))
                    .label(if revoked { "已吊销" } else { "吊销" }),
            )
            .child(
                Button::new(format!("component-trust-remove-{key_id}"))
                    .ghost()
                    .h(px(28.))
                    .px(px(9.))
                    .disabled(self.apps.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apps_remove_trust(remove_id.clone(), cx);
                    }))
                    .label("移除"),
            )
            .test_support()
            .into_any_element()
    }

    fn apps_audit_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.apps.busy;
        let mut body = v_flex().w_full().gap(px(10.));
        if let Some(error) = self.apps.audit_error.clone() {
            body = body.child(
                div()
                    .id("component-audit-error")
                    .w_full()
                    .child(notice_banner(theme::danger(), IconName::CircleAlert, error))
                    .test_support(),
            );
        }
        if let Some(notice) = self.apps.audit_notice.clone() {
            body = body.child(
                div()
                    .id("component-audit-notice")
                    .w_full()
                    .child(notice_banner(
                        theme::success(),
                        IconName::CircleCheck,
                        notice,
                    ))
                    .test_support(),
            );
        }
        let mut actions = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(
                Button::new("component-audit-clear")
                    .ghost()
                    .h(px(29.))
                    .px(px(9.))
                    .disabled(busy || self.apps.audit.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.apps_request_audit_clear(cx)))
                    .label("清空审计"),
            )
            .child(
                Button::new("component-audit-copy")
                    .secondary()
                    .h(px(29.))
                    .px(px(10.))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.apps_copy_audit(cx)))
                    .label("复制脱敏 JSON"),
            );
        if self.apps.audit_clear_confirm {
            actions = actions
                .child(
                    Button::new("component-audit-clear-confirm")
                        .danger()
                        .h(px(29.))
                        .px(px(10.))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.apps_confirm_audit_clear(cx)))
                        .label("确认清空"),
                )
                .child(
                    Button::new("component-audit-clear-cancel")
                        .ghost()
                        .h(px(29.))
                        .px(px(10.))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.apps_cancel_audit_clear(cx)))
                        .label("取消"),
                );
        }
        body = body.child(actions);
        body = body.child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w(px(220.)).child(apps_input_element(
                    self.apps.audit_export_path_input.as_ref(),
                    "component-audit-export-path",
                )))
                .child(
                    Button::new("component-audit-export")
                        .secondary()
                        .h(px(30.))
                        .px(px(10.))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.apps_export_audit(cx)))
                        .label("导出脱敏 JSON"),
                ),
        );
        body = body.child(
            div()
                .text_size(px(9.8))
                .text_color(theme::text_faint())
                .child("导出仅包含白名单元数据，不包含公钥、签名、路径或错误原文；目标文件已存在时拒绝覆盖，预览模式不写盘。"),
        );
        let mut list = v_flex()
            .id("component-audit-list")
            .w_full()
            .gap(px(5.))
            .test_support();
        if self.apps.audit.is_empty() {
            list = list.child(apps_empty_state(
                "component-audit-empty",
                IconName::ScrollText,
                "暂无组件审计记录",
                "组件安装、回滚、移除、信任变更与恢复清理都会写入脱敏操作审计。",
            ));
        } else {
            for (index, event) in self.apps.audit.iter().enumerate() {
                list = list.child(self.apps_audit_row(index, event));
            }
        }
        body = body.child(list);
        apps_panel(
            IconName::ScrollText,
            theme::warning(),
            "组件审计",
            "时间 · 操作 · 组件/密钥目标 · 版本 · 结果 · 错误码；不包含敏感材料或原始错误详情",
            Some(self.apps.audit.len().to_string()),
            body.into_any_element(),
        )
    }

    fn apps_audit_row(&self, index: usize, event: &ComponentAuditEvent) -> AnyElement {
        let outcome_tone = match event.outcome {
            ComponentAuditOutcome::Success => theme::success(),
            ComponentAuditOutcome::Failure => theme::danger(),
        };
        let target = event
            .component_id
            .clone()
            .or_else(|| event.key_id.as_ref().map(|key| format!("key:{key}")))
            .unwrap_or_else(|| "—".to_owned());
        let version = event.version.clone().unwrap_or_else(|| "—".to_owned());
        let error_code = event.error_code.clone().unwrap_or_else(|| "—".to_owned());
        h_flex()
            .id(format!("component-audit-row-{index}"))
            .w_full()
            .items_center()
            .gap(px(8.))
            .px(px(9.))
            .py(px(7.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface_inset().opacity(0.52))
            .child(
                div()
                    .w(px(146.))
                    .flex_shrink_0()
                    .text_size(px(9.5))
                    .text_color(theme::text_faint())
                    .child(format_unix_utc(event.timestamp)),
            )
            .child(
                div()
                    .w(px(76.))
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(theme::text_body())
                    .child(audit_operation_label(event.operation)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(px(10.5))
                    .text_color(theme::text_strong())
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(target),
            )
            .child(
                div()
                    .w(px(72.))
                    .flex_shrink_0()
                    .text_size(px(10.))
                    .text_color(theme::text_muted())
                    .child(version),
            )
            .child(
                div()
                    .w(px(48.))
                    .flex_shrink_0()
                    .text_size(px(10.))
                    .text_color(outcome_tone)
                    .child(audit_outcome_label(event.outcome)),
            )
            .child(
                div()
                    .w(px(158.))
                    .flex_shrink_0()
                    .text_size(px(9.5))
                    .text_color(theme::text_faint())
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(error_code),
            )
            .test_support()
            .into_any_element()
    }
}

fn apps_mode_badge(preview: bool) -> AnyElement {
    let tone = if preview {
        theme::warning()
    } else {
        theme::success()
    };
    div()
        .px(px(8.))
        .py(px(4.))
        .rounded(px(999.))
        .bg(tone.opacity(0.10))
        .border_1()
        .border_color(tone.opacity(0.25))
        .text_size(px(10.))
        .font_medium()
        .text_color(tone)
        .child(if preview {
            "可交互预览"
        } else {
            "本地工作区"
        })
        .into_any_element()
}

fn apps_stat(id: &'static str, label: &'static str, value: usize, tone: Hsla) -> AnyElement {
    v_flex()
        .id(format!("apps-stat-{id}"))
        .flex_1()
        .min_w(px(0.))
        .gap(px(3.))
        .px(px(11.))
        .py(px(9.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme::hairline_soft())
        .bg(theme::surface())
        .child(
            div()
                .text_size(px(10.))
                .text_color(theme::text_faint())
                .child(label),
        )
        .child(
            div()
                .text_size(px(19.))
                .font_semibold()
                .text_color(tone)
                .child(value.to_string()),
        )
        .test_support()
        .into_any_element()
}

fn apps_panel(
    icon: IconName,
    tone: Hsla,
    title: &'static str,
    subtitle: impl Into<SharedString>,
    badge: Option<String>,
    body: AnyElement,
) -> AnyElement {
    v_flex()
        .w_full()
        .flex_shrink_0()
        .overflow_hidden()
        .rounded(px(12.))
        .border_1()
        .border_color(theme::hairline_soft())
        .bg(theme::surface())
        .child(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(9.))
                .px(px(14.))
                .py(px(11.))
                .border_b_1()
                .border_color(theme::hairline_soft())
                .child(theme::icon(icon, 15., tone))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child(title),
                )
                .when_some(badge, |this, badge| {
                    this.child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(999.))
                            .bg(theme::surface_raised())
                            .text_size(px(9.5))
                            .text_color(theme::text_muted())
                            .child(badge),
                    )
                })
                .child(div().flex_1())
                .child(
                    div()
                        .max_w(px(620.))
                        .text_size(px(10.))
                        .text_color(theme::text_faint())
                        .child(subtitle.into()),
                ),
        )
        .child(div().w_full().p(px(14.)).child(body))
        .into_any_element()
}

fn apps_empty_state(
    id: &'static str,
    icon: IconName,
    title: &'static str,
    detail: &'static str,
) -> AnyElement {
    v_flex()
        .id(id)
        .w_full()
        .min_h(px(150.))
        .items_center()
        .justify_center()
        .gap(px(7.))
        .p(px(14.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme::hairline_soft())
        .bg(theme::surface_inset().opacity(0.42))
        .child(icon_tile(icon, theme::text_muted(), 38.))
        .child(
            div()
                .text_size(px(12.5))
                .font_semibold()
                .text_color(theme::text_body())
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
        .test_support()
        .into_any_element()
}

fn apps_tag(label: impl Into<SharedString>, tone: Hsla) -> AnyElement {
    div()
        .px(px(7.))
        .py(px(2.))
        .rounded(px(6.))
        .bg(tone.opacity(0.10))
        .border_1()
        .border_color(tone.opacity(0.22))
        .text_size(px(9.5))
        .font_medium()
        .text_color(tone)
        .child(label.into())
        .into_any_element()
}

fn apps_meta_chip(label: &'static str, value: &str) -> AnyElement {
    h_flex()
        .items_center()
        .gap(px(5.))
        .px(px(8.))
        .py(px(4.))
        .rounded(px(7.))
        .bg(theme::surface_raised().opacity(0.72))
        .border_1()
        .border_color(theme::hairline_soft())
        .child(
            div()
                .text_size(px(9.5))
                .text_color(theme::text_faint())
                .child(label),
        )
        .child(
            div()
                .text_size(px(10.))
                .font_medium()
                .text_color(theme::text_body())
                .child(value.to_owned()),
        )
        .into_any_element()
}

fn apps_field_label(label: &'static str, hint: &'static str) -> AnyElement {
    h_flex()
        .items_center()
        .gap(px(7.))
        .child(
            div()
                .text_size(px(10.5))
                .font_medium()
                .text_color(theme::text_body())
                .child(label),
        )
        .child(
            div()
                .text_size(px(9.8))
                .text_color(theme::text_faint())
                .child(hint),
        )
        .into_any_element()
}

fn apps_field(label: &'static str, hint: &'static str, control: AnyElement) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(4.))
        .child(apps_field_label(label, hint))
        .child(control)
        .into_any_element()
}

fn apps_input_element(input: Option<&Entity<InputState>>, id: &'static str) -> AnyElement {
    match input {
        Some(input) => Input::new(input).id(id).w_full().into_any_element(),
        None => div().w_full().h(px(30.)).into_any_element(),
    }
}

fn apps_toggle_button(
    id: &'static str,
    label: &'static str,
    active: bool,
    disabled: bool,
    listener: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    Button::new(id)
        .when(active, |button| button.secondary())
        .when(!active, |button| button.ghost())
        .h(px(29.))
        .px(px(9.))
        .disabled(disabled)
        .on_click(listener)
        .label(label)
        .into_any_element()
}

fn mask_public_key(public_key: &str) -> String {
    let chars = public_key.chars().collect::<Vec<_>>();
    if chars.len() <= 12 {
        return "••••".to_owned();
    }
    let prefix = chars.iter().take(6).collect::<String>();
    let suffix = chars
        .iter()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>();
    format!("{prefix}…{suffix}")
}

fn short_hash(hash: &str) -> String {
    if hash.len() <= 16 {
        return hash.to_owned();
    }
    format!("{}…{}", &hash[..8], &hash[hash.len() - 8..])
}

#[allow(clippy::items_after_test_module)]
#[cfg(test)]
mod tests {
    use std::fs;

    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{ScrollDelta, point, px};
    use orbit_runtime::{
        ComponentAuditOperation, ComponentUpdateStatus, NativeRuntime, RuntimePaths,
    };

    use super::PREVIEW_PACKAGE_ID;
    use crate::app::OrbitShell;
    use crate::model::AppSection;

    #[derive(Clone, Copy)]
    enum AppsField {
        PackagePath,
        IndexPath,
        AuditExportPath,
        TrustId,
        TrustPublicKey,
        TrustEncoding,
        TrustRemark,
        TrustRevokeReason,
    }

    fn apps_input_handle(
        view: &gpui_kit::Entity<OrbitShell>,
        app: &gpui_kit::App,
        field: AppsField,
    ) -> gpui_kit::Entity<gpui_kit::component::input::InputState> {
        match field {
            AppsField::PackagePath => view.read(app).apps.package_path_input.clone(),
            AppsField::IndexPath => view.read(app).apps.index_path_input.clone(),
            AppsField::AuditExportPath => view.read(app).apps.audit_export_path_input.clone(),
            AppsField::TrustId => view.read(app).apps.trust_id_input.clone(),
            AppsField::TrustPublicKey => view.read(app).apps.trust_public_key_input.clone(),
            AppsField::TrustEncoding => view.read(app).apps.trust_encoding_input.clone(),
            AppsField::TrustRemark => view.read(app).apps.trust_remark_input.clone(),
            AppsField::TrustRevokeReason => view.read(app).apps.trust_revoke_reason_input.clone(),
        }
        .expect("apps input should be initialized")
    }

    fn set_apps_input(
        view: &gpui_kit::Entity<OrbitShell>,
        app: &mut gpui_kit::App,
        window: &mut gpui_kit::Window,
        field: AppsField,
        value: &str,
    ) {
        let input = apps_input_handle(view, app, field);
        input.update(app, |state, cx| state.set_value(value, window, cx));
    }

    fn set_trust_json(
        view: &gpui_kit::Entity<OrbitShell>,
        app: &mut gpui_kit::App,
        window: &mut gpui_kit::Window,
        value: &str,
    ) {
        view.update(app, |shell, cx| {
            let input = shell
                .apps
                .trust_json_input
                .as_ref()
                .expect("trust JSON input")
                .clone();
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        });
    }

    fn trust_json_value(view: &gpui_kit::Entity<OrbitShell>, app: &gpui_kit::App) -> String {
        view.read(app)
            .apps
            .trust_json_input
            .as_ref()
            .expect("trust JSON input")
            .read(app)
            .value()
            .to_string()
    }

    fn click_apps(window: &mut gpui_kit::Window, app: &mut gpui_kit::App, id: &str) {
        let element_id = id.to_owned();
        for _ in 0..6 {
            let target = window
                .try_find(element_id.clone())
                .unwrap_or_else(|| panic!("missing apps test anchor {id}"));
            if target.visible() {
                break;
            }
            let viewport = window.try_find("apps-view").expect("apps view").bounds();
            let delta_y = viewport.center().y - target.bounds().center().y;
            window.scroll(
                "apps-view",
                ScrollDelta::Pixels(point(px(0.), delta_y)),
                app,
            );
            window.render_frame(app);
        }
        let target = window
            .try_find(element_id.clone())
            .unwrap_or_else(|| panic!("missing apps test anchor {id}"));
        assert!(target.visible(), "{id} should be visible after scrolling");
        window.click(element_id, app);
        window.render_frame(app);
    }

    #[gpui_kit::test]
    fn apps_preview_navigation_and_sample_data(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
        cx.update(|window, app| {
            window.render_frame(app);
            assert!(window.try_find("nav-apps").is_some());
            assert_eq!(view.read(app).model.active_section, AppSection::Fleet);
            assert!(
                view.read(app)
                    .palette_commands("应用中心")
                    .iter()
                    .any(|command| command.id == "nav-apps")
            );

            window.click("nav-apps", app);
            window.render_frame(app);
            assert_eq!(view.read(app).model.active_section, AppSection::Apps);
            assert!(view.read(app).apps.preview);
            assert_eq!(view.read(app).apps.installed.len(), 3);
            assert_eq!(view.read(app).apps.trust.keys.len(), 2);
            assert_eq!(view.read(app).apps.trust.revocations.len(), 1);
            assert!(!view.read(app).apps.audit.is_empty());
            assert_eq!(view.read(app).apps.update_checks.len(), 4);

            for id in [
                "apps-view",
                "apps-preview-banner",
                "apps-refresh",
                "components-recover",
                "components-list",
                "component-row-com.orbitdesk.notes",
                "component-row-com.orbitdesk.metrics",
                "component-row-com.orbitdesk.snippets",
                "component-package-path",
                "component-validate",
                "component-install",
                "component-allow-untrusted",
                "component-force",
                "components-index-path",
                "components-check-updates",
                "components-update-list",
                "components-update-row-0",
                "component-trust-list",
                "component-trust-row-release-2027",
                "component-trust-row-legacy-2026",
                "component-trust-id",
                "component-trust-public-key",
                "component-trust-encoding",
                "component-trust-remark",
                "component-trust-add",
                "component-trust-revoke-release-2027",
                "component-trust-revoke-reason",
                "component-trust-remove-release-2027",
                "components-trust-json",
                "component-trust-import",
                "component-trust-export",
                "component-audit-list",
                "component-audit-row-0",
                "component-audit-clear",
                "component-audit-export-path",
                "component-audit-export",
            ] {
                assert!(
                    window.try_find(id).is_some(),
                    "missing apps test anchor {id}"
                );
            }
        });
    }

    #[gpui_kit::test]
    fn apps_preview_validates_installs_rolls_back_removes_and_blocks_when_busy(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-apps", app);
            window.render_frame(app);
            let initial_installed = view.read(app).apps.installed.len();
            let initial_audit = view.read(app).apps.audit.len();

            set_apps_input(
                &view,
                app,
                window,
                AppsField::PackagePath,
                "/tmp/orbitdesk-preview-component.zip",
            );
            window.click("component-validate", app);
            window.render_frame(app);
            assert!(window.try_find("component-report").is_some());
            assert_eq!(view.read(app).apps.installed.len(), initial_installed);
            assert_eq!(view.read(app).apps.audit.len(), initial_audit);
            assert!(
                view.read(app)
                    .apps
                    .validation_report
                    .as_ref()
                    .is_some_and(|report| report.valid && report.signature_verified)
            );

            window.click("component-allow-untrusted", app);
            window.render_frame(app);
            assert!(view.read(app).apps.allow_untrusted);
            window.click("component-validate", app);
            window.render_frame(app);
            assert!(view.read(app).apps.validation_report.as_ref().is_some_and(
                |report| report.valid && !report.signature_required && !report.signature_verified
            ));

            window.click("component-force", app);
            window.render_frame(app);
            assert!(view.read(app).apps.force);
            let audit_before_install = view.read(app).apps.audit.len();
            window.click("component-install", app);
            window.render_frame(app);
            assert_eq!(view.read(app).apps.installed.len(), initial_installed + 1);
            assert_eq!(view.read(app).apps.audit.len(), audit_before_install + 1);
            assert!(
                window
                    .try_find(format!("component-row-{PREVIEW_PACKAGE_ID}"))
                    .is_some()
            );
            assert!(
                view.read(app)
                    .apps
                    .install_result
                    .as_ref()
                    .is_some_and(|result| result.untrusted_override)
            );

            window.click("component-rollback-com.orbitdesk.notes", app);
            window.render_frame(app);
            let notes = view
                .read(app)
                .apps
                .installed
                .iter()
                .find(|component| component.component_id == "com.orbitdesk.notes")
                .expect("notes component");
            assert_eq!(
                notes
                    .current
                    .as_ref()
                    .map(|release| release.manifest.version.as_str()),
                Some("2.0.0")
            );
            assert_eq!(
                notes
                    .previous
                    .as_ref()
                    .map(|release| release.manifest.version.as_str()),
                Some("2.1.0")
            );

            window.click("component-remove-com.orbitdesk.metrics", app);
            window.render_frame(app);
            assert!(
                window
                    .try_find("component-remove-confirm-com.orbitdesk.metrics")
                    .is_some()
            );
            window.click("component-remove-cancel-com.orbitdesk.metrics", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .apps
                    .installed
                    .iter()
                    .any(|component| component.component_id == "com.orbitdesk.metrics")
            );
            window.click("component-remove-com.orbitdesk.metrics", app);
            window.render_frame(app);
            window.click("component-remove-confirm-com.orbitdesk.metrics", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .apps
                    .installed
                    .iter()
                    .all(|component| component.component_id != "com.orbitdesk.metrics")
            );

            let audit_before_recover = view.read(app).apps.audit.len();
            window.click("components-recover", app);
            window.render_frame(app);
            assert_eq!(view.read(app).apps.audit.len(), audit_before_recover + 1);
            assert!(
                view.read(app)
                    .apps
                    .audit
                    .last()
                    .is_some_and(|event| event.operation == ComponentAuditOperation::Recover)
            );

            let installed_before_busy = view.read(app).apps.installed.len();
            let trust_before_busy = view.read(app).apps.trust.keys.len();
            let audit_before_busy = view.read(app).apps.audit.len();
            view.update(app, |shell, cx| {
                shell.apps.busy = true;
                shell.apps_validate_package(cx);
                shell.apps_install_package(cx);
                shell.apps_rollback_component("com.orbitdesk.notes".to_owned(), cx);
                shell.apps_request_remove("com.orbitdesk.notes".to_owned(), cx);
                shell.apps_add_trust(window, cx);
                shell.apps_request_audit_clear(cx);
            });
            window.render_frame(app);
            assert!(window.try_find("apps-error").is_none());
            assert_eq!(view.read(app).apps.installed.len(), installed_before_busy);
            assert_eq!(view.read(app).apps.trust.keys.len(), trust_before_busy);
            assert_eq!(view.read(app).apps.audit.len(), audit_before_busy);
            assert!(view.read(app).apps.remove_confirm.is_none());
            assert!(!view.read(app).apps.audit_clear_confirm);
        });
    }

    #[gpui_kit::test]
    fn apps_preview_update_check_validates_index_path_and_lists_all_statuses(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-apps", app);
            window.render_frame(app);
            let statuses = view
                .read(app)
                .apps
                .update_checks
                .iter()
                .map(|check| check.status)
                .collect::<Vec<_>>();
            for status in [
                ComponentUpdateStatus::UpdateAvailable,
                ComponentUpdateStatus::UpToDate,
                ComponentUpdateStatus::UnknownComponent,
                ComponentUpdateStatus::DowngradeRejected,
            ] {
                assert!(statuses.contains(&status));
            }
            for index in 0..4 {
                assert!(
                    window
                        .try_find(format!("components-update-row-{index}"))
                        .is_some()
                );
            }

            set_apps_input(
                &view,
                app,
                window,
                AppsField::IndexPath,
                "relative/components/index.json",
            );
            click_apps(window, app, "components-check-updates");
            assert!(window.try_find("components-update-error").is_some());
            assert!(window.try_find("apps-error").is_some());
            assert!(
                view.read(app)
                    .apps
                    .update_error
                    .as_deref()
                    .is_some_and(|error| error.contains("绝对路径"))
            );

            set_apps_input(
                &view,
                app,
                window,
                AppsField::IndexPath,
                "/tmp/orbitdesk-preview-index.json",
            );
            click_apps(window, app, "components-check-updates");
            assert!(window.try_find("components-update-error").is_none());
            assert!(window.try_find("apps-notice").is_some());
            assert_eq!(view.read(app).apps.update_checks.len(), 4);
            assert!(view.read(app).apps.notice.as_deref().is_some_and(|notice| {
                notice.contains("预览模式") && notice.contains("未读取文件")
            }));
        });
    }

    #[gpui_kit::test]
    fn apps_preview_trust_add_revoke_remove_import_export_and_limits(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-apps", app);
            window.render_frame(app);
            let initial_keys = view.read(app).apps.trust.keys.len();
            let hex_key = "ab".repeat(32);

            set_apps_input(&view, app, window, AppsField::TrustId, "release-test");
            set_apps_input(&view, app, window, AppsField::TrustPublicKey, &hex_key);
            set_apps_input(&view, app, window, AppsField::TrustEncoding, "hex");
            set_apps_input(&view, app, window, AppsField::TrustRemark, "测试发布公钥");
            click_apps(window, app, "component-trust-add");
            assert_eq!(view.read(app).apps.trust.keys.len(), initial_keys + 1);
            assert!(
                window
                    .try_find("component-trust-row-release-test")
                    .is_some()
            );
            assert!(
                apps_input_handle(&view, app, AppsField::TrustId)
                    .read(app)
                    .value()
                    .is_empty()
            );
            assert!(
                apps_input_handle(&view, app, AppsField::TrustPublicKey)
                    .read(app)
                    .value()
                    .is_empty()
            );

            set_apps_input(&view, app, window, AppsField::TrustRevokeReason, "测试轮换");
            click_apps(window, app, "component-trust-revoke-release-test");
            assert!(
                view.read(app)
                    .apps
                    .trust
                    .revocations
                    .iter()
                    .any(|revocation| {
                        revocation.key_id == "release-test"
                            && revocation.reason.as_deref() == Some("测试轮换")
                    })
            );

            click_apps(window, app, "component-trust-remove-release-test");
            assert!(
                view.read(app)
                    .apps
                    .trust
                    .keys
                    .iter()
                    .all(|key| key.key_id != "release-test")
            );
            assert!(
                view.read(app)
                    .apps
                    .trust
                    .revocations
                    .iter()
                    .all(|revocation| revocation.key_id != "release-test")
            );

            click_apps(window, app, "component-trust-export");
            let exported = trust_json_value(&view, app);
            let clipboard = app
                .read_from_clipboard()
                .and_then(|item| item.text())
                .expect("trust export clipboard");
            assert_eq!(exported, clipboard);
            let exported_json: serde_json::Value =
                serde_json::from_str(&exported).expect("trust export JSON");
            assert_eq!(exported_json["schema_version"], 1);
            assert!(exported.contains("release-2027"));
            assert!(!exported.contains("PRIVATE KEY"));

            let import_value = serde_json::json!({
                "schema_version": 1,
                "keys": [{
                    "key_id": "imported-test",
                    "public_key": "cd".repeat(32),
                    "public_key_encoding": "hex",
                    "note": "导入的发布密钥",
                }],
                "revocations": [],
            });
            let import_bundle =
                serde_json::to_string_pretty(&import_value).expect("pretty trust JSON");
            set_trust_json(&view, app, window, &import_bundle);
            click_apps(window, app, "component-trust-import");
            assert!(
                view.read(app)
                    .apps
                    .trust
                    .keys
                    .iter()
                    .any(|key| key.key_id == "imported-test")
            );
            assert!(
                window
                    .try_find("component-trust-row-imported-test")
                    .is_some()
            );
            assert!(trust_json_value(&view, app).is_empty());

            let long_id = "x".repeat(129);
            set_apps_input(&view, app, window, AppsField::TrustId, &long_id);
            set_apps_input(
                &view,
                app,
                window,
                AppsField::TrustPublicKey,
                &format!("ef{}", "12".repeat(31)),
            );
            click_apps(window, app, "component-trust-add");
            assert!(window.try_find("component-trust-error").is_some());
            assert!(
                view.read(app)
                    .apps
                    .trust_error
                    .as_deref()
                    .is_some_and(|error| error.contains("128"))
            );

            set_apps_input(&view, app, window, AppsField::TrustId, "private-test");
            set_apps_input(
                &view,
                app,
                window,
                AppsField::TrustPublicKey,
                "-----BEGIN PRIVATE KEY-----",
            );
            click_apps(window, app, "component-trust-add");
            assert!(
                view.read(app)
                    .apps
                    .trust_error
                    .as_deref()
                    .is_some_and(|error| error.contains("私钥"))
            );

            set_apps_input(&view, app, window, AppsField::TrustId, "encoding-test");
            set_apps_input(
                &view,
                app,
                window,
                AppsField::TrustPublicKey,
                &"12".repeat(32),
            );
            set_apps_input(&view, app, window, AppsField::TrustEncoding, "base64");
            click_apps(window, app, "component-trust-add");
            assert!(
                view.read(app)
                    .apps
                    .trust_error
                    .as_deref()
                    .is_some_and(|error| error.contains("hex"))
            );
        });
    }

    #[gpui_kit::test]
    fn apps_preview_audit_export_copy_clear_and_never_writes_disk(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let temporary = tempfile::tempdir().expect("tempdir");
        let existing = temporary.path().join("existing-audit.json");
        fs::write(&existing, "keep-existing").expect("existing file");
        let fresh = temporary.path().join("fresh-audit.json");
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-apps", app);
            window.render_frame(app);
            let initial_events = view.read(app).apps.audit.len();
            assert!(initial_events > 0);

            set_apps_input(
                &view,
                app,
                window,
                AppsField::AuditExportPath,
                "relative/audit.json",
            );
            click_apps(window, app, "component-audit-export");
            assert!(window.try_find("component-audit-error").is_some());
            assert!(
                view.read(app)
                    .apps
                    .audit_error
                    .as_deref()
                    .is_some_and(|error| error.contains("绝对路径"))
            );

            set_apps_input(
                &view,
                app,
                window,
                AppsField::AuditExportPath,
                &existing.to_string_lossy(),
            );
            click_apps(window, app, "component-audit-export");
            assert_eq!(
                fs::read_to_string(&existing).expect("existing audit"),
                "keep-existing"
            );
            assert!(
                view.read(app)
                    .apps
                    .audit_notice
                    .as_deref()
                    .is_some_and(|notice| notice.contains("未写入磁盘"))
            );

            set_apps_input(
                &view,
                app,
                window,
                AppsField::AuditExportPath,
                &fresh.to_string_lossy(),
            );
            click_apps(window, app, "component-audit-export");
            assert!(!fresh.exists(), "preview export must not create files");
            let exported = view
                .read(app)
                .apps
                .last_audit_export_json
                .clone()
                .expect("preview audit JSON");
            let mut document: serde_json::Value =
                serde_json::from_str(&exported).expect("audit JSON");
            assert!(document["exported_at"].is_u64());
            document
                .as_object_mut()
                .expect("audit object")
                .remove("exported_at");
            assert_eq!(document["schema_version"], 1);
            assert_eq!(document["source"], "orbitdesk-component-audit");
            assert_eq!(
                document["events"].as_array().expect("events").len(),
                initial_events
            );
            for field in ["public_key", "signature", "private_key", "path", "message"] {
                assert!(!exported.contains(&format!("\"{field}\"")));
            }

            click_apps(window, app, "component-audit-copy");
            let clipboard = app
                .read_from_clipboard()
                .and_then(|item| item.text())
                .expect("copied audit JSON");
            let mut clipboard_json: serde_json::Value =
                serde_json::from_str(&clipboard).expect("clipboard audit JSON");
            assert!(clipboard_json["exported_at"].is_u64());
            clipboard_json
                .as_object_mut()
                .expect("clipboard audit object")
                .remove("exported_at");
            assert_eq!(clipboard_json, document);

            click_apps(window, app, "component-audit-clear");
            assert!(window.try_find("component-audit-clear-confirm").is_some());
            assert!(window.try_find("component-audit-clear-cancel").is_some());
            click_apps(window, app, "component-audit-clear-cancel");
            assert_eq!(view.read(app).apps.audit.len(), initial_events);
            click_apps(window, app, "component-audit-clear");
            click_apps(window, app, "component-audit-clear-confirm");
            assert!(view.read(app).apps.audit.is_empty());
            assert!(window.try_find("component-audit-empty").is_some());
        });
    }

    #[gpui_kit::test]
    fn apps_runtime_empty_state_and_validation_errors(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let temporary = tempfile::tempdir().expect("tempdir");
        let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temporary.path()))
            .expect("open runtime");
        let (view, cx) =
            cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));
        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-apps", app);
            window.render_frame(app);
            assert!(!view.read(app).apps.preview);
            assert!(window.try_find("apps-preview-banner").is_none());
            assert!(window.try_find("components-empty").is_some());
            assert!(window.try_find("component-trust-empty").is_some());
            assert!(window.try_find("component-audit-empty").is_some());
            assert!(window.try_find("components-update-empty").is_some());
            assert!(view.read(app).apps.installed.is_empty());
            assert!(view.read(app).apps.trust.keys.is_empty());
            assert!(view.read(app).apps.audit.is_empty());

            set_apps_input(
                &view,
                app,
                window,
                AppsField::PackagePath,
                "relative/plugin.zip",
            );
            window.click("component-validate", app);
            window.render_frame(app);
            assert!(window.try_find("component-report-error").is_some());
            assert!(window.try_find("apps-error").is_some());
            assert!(
                view.read(app)
                    .apps
                    .report_error
                    .as_deref()
                    .is_some_and(|error| error.contains("绝对路径"))
            );

            let missing = temporary.path().join("missing-component.zip");
            set_apps_input(
                &view,
                app,
                window,
                AppsField::PackagePath,
                &missing.to_string_lossy(),
            );
            window.click("component-validate", app);
            window.render_frame(app);
            assert!(window.try_find("component-report-error").is_some());
            assert!(
                view.read(app)
                    .apps
                    .report_error
                    .as_deref()
                    .is_some_and(|error| error.contains("组件包"))
            );

            window.click("components-check-updates", app);
            window.render_frame(app);
            assert!(window.try_find("components-update-error").is_some());
            assert!(view.read(app).apps.update_checks.is_empty());
            assert!(
                view.read(app)
                    .apps
                    .update_error
                    .as_deref()
                    .is_some_and(|error| error.contains("COMPONENT_INDEX_NOT_FOUND"))
            );

            window.click("components-recover", app);
            window.render_frame(app);
            assert!(window.try_find("apps-notice").is_some());
            assert!(
                view.read(app)
                    .apps
                    .audit
                    .iter()
                    .any(|event| event.operation == ComponentAuditOperation::Recover)
            );
            assert!(window.try_find("component-audit-row-0").is_some());
        });
    }

    #[gpui_kit::test]
    fn apps_runtime_trust_audit_export_overwrite_policy_and_clear(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let temporary = tempfile::tempdir().expect("tempdir");
        let data_dir = temporary.path().join("workspace");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(&data_dir)).expect("open runtime");
        let existing = temporary.path().join("existing-real-audit.json");
        fs::write(&existing, "do-not-overwrite").expect("existing audit");
        let export_path = temporary.path().join("real-audit.json");
        let (view, cx) =
            cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));
        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-apps", app);
            window.render_frame(app);
            let hex_key = "9a".repeat(32);

            set_apps_input(&view, app, window, AppsField::TrustId, "release-real");
            set_apps_input(&view, app, window, AppsField::TrustPublicKey, &hex_key);
            set_apps_input(
                &view,
                app,
                window,
                AppsField::TrustRemark,
                "真实工作区发布密钥",
            );
            click_apps(window, app, "component-trust-add");
            assert!(
                view.read(app)
                    .apps
                    .trust
                    .keys
                    .iter()
                    .any(|key| key.key_id == "release-real")
            );
            assert!(
                window
                    .try_find("component-trust-row-release-real")
                    .is_some()
            );
            assert!(data_dir.join("components").join("trust.json").is_file());
            assert!(window.try_find("component-audit-row-0").is_some());

            click_apps(window, app, "component-trust-export");
            let exported_trust = trust_json_value(&view, app);
            assert!(exported_trust.contains("release-real"));
            assert!(!exported_trust.contains("PRIVATE KEY"));

            set_apps_input(
                &view,
                app,
                window,
                AppsField::AuditExportPath,
                &existing.to_string_lossy(),
            );
            click_apps(window, app, "component-audit-export");
            assert!(window.try_find("component-audit-error").is_some());
            assert!(
                view.read(app)
                    .apps
                    .audit_error
                    .as_deref()
                    .is_some_and(|error| error.contains("拒绝覆盖"))
            );
            assert_eq!(
                fs::read_to_string(&existing).expect("unchanged existing audit"),
                "do-not-overwrite"
            );

            set_apps_input(
                &view,
                app,
                window,
                AppsField::AuditExportPath,
                &export_path.to_string_lossy(),
            );
            click_apps(window, app, "component-audit-export");
            assert!(export_path.is_file());
            let exported = fs::read_to_string(&export_path).expect("real audit export");
            let document: serde_json::Value =
                serde_json::from_str(&exported).expect("real audit JSON");
            assert_eq!(document["source"], "orbitdesk-component-audit");
            assert!(
                document["events"]
                    .as_array()
                    .expect("events")
                    .iter()
                    .any(|event| event["operation"] == "trust_add")
            );
            assert!(!exported.contains(&hex_key));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                assert_eq!(
                    fs::metadata(&export_path)
                        .expect("audit metadata")
                        .permissions()
                        .mode()
                        & 0o777,
                    0o600
                );
            }

            click_apps(window, app, "component-audit-clear");
            click_apps(window, app, "component-audit-clear-confirm");
            assert!(view.read(app).apps.audit.is_empty());
            assert!(window.try_find("component-audit-empty").is_some());
            assert!(
                view.read(app)
                    .open_runtime()
                    .expect("runtime")
                    .component_audit_blocking()
                    .expect("audit")
                    .is_empty()
            );
        });
    }
}

impl OrbitShell {
    pub(super) fn ensure_apps_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.apps.package_path_input.is_none() {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("组件包绝对路径，例如 /tmp/plugin-1.0.0.zip")
            });
            input.update(cx, |state, cx| {
                state.set_value(self.apps.package_path.clone(), window, cx);
            });
            self.apps.package_path_input = Some(input);
        }
        if self.apps.index_path_input.is_none() {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder("离线更新索引绝对路径"));
            input.update(cx, |state, cx| {
                state.set_value(self.apps.index_path.clone(), window, cx);
            });
            self.apps.index_path_input = Some(input);
        }
        if self.apps.trust_id_input.is_none() {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("公钥 ID，例如 release-2027（最多 128 字节）")
            });
            self.apps.trust_id_input = Some(input);
        }
        if self.apps.trust_public_key_input.is_none() {
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder("Ed25519 公钥：64 位 hex 或标准 base64")
            });
            self.apps.trust_public_key_input = Some(input);
        }
        if self.apps.trust_encoding_input.is_none() {
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder("留空自动识别；也可填 hex / base64")
            });
            self.apps.trust_encoding_input = Some(input);
        }
        if self.apps.trust_remark_input.is_none() {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder("可选备注（最多 512 字节）"));
            self.apps.trust_remark_input = Some(input);
        }
        if self.apps.trust_revoke_reason_input.is_none() {
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder("吊销原因（可选，最多 512 字节）")
            });
            self.apps.trust_revoke_reason_input = Some(input);
        }
        if self.apps.trust_json_input.is_none() {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder("粘贴信任注册表 JSON（仅包含公钥与吊销元数据，最多 1 MiB）")
                    .rows(5)
            });
            self.apps.trust_json_input = Some(input);
        }
        if self.apps.audit_export_path_input.is_none() {
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder("导出目标绝对路径（不存在的文件）")
            });
            input.update(cx, |state, cx| {
                state.set_value(self.apps.audit_export_path.clone(), window, cx);
            });
            self.apps.audit_export_path_input = Some(input);
        }
    }

    pub(super) fn enter_apps(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_apps_inputs(window, cx);
        if !self.apps.preview
            && let Some(runtime) = self.open_runtime()
            && let Err(error) = self.apps.reload_from_runtime(&runtime)
        {
            self.fail_apps(error);
        }
        cx.notify();
    }

    pub(super) fn refresh_apps(&mut self, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        if self.apps.preview {
            self.apps.reset_preview_data();
            self.succeed_apps("预览模式：已刷新示例数据（仅内存，未访问磁盘或网络）");
        } else if let Some(runtime) = self.open_runtime() {
            self.apps.busy = true;
            self.apps.error = None;
            self.apps.notice = None;
            let result = self.apps.reload_from_runtime(&runtime);
            self.apps.busy = false;
            match result {
                Ok(()) => self.succeed_apps("应用中心数据已刷新"),
                Err(error) => self.fail_apps(error),
            }
        } else {
            self.apps.error = Some("当前工作区不可用，无法刷新应用中心。".to_owned());
            self.apps.notice = None;
        }
        cx.notify();
    }

    fn fail_apps(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.apps.error = Some(message.clone());
        self.apps.notice = None;
        self.model.activity = message;
    }

    fn succeed_apps(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.apps.notice = Some(message.clone());
        self.apps.error = None;
        self.model.activity = message;
    }

    fn fail_apps_report(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.apps.report_error = Some(message.clone());
        self.fail_apps(message);
    }

    fn push_preview_audit(&mut self, event: ComponentAuditEvent) {
        if self.apps.audit.len() >= COMPONENT_AUDIT_MAX_ENTRIES {
            self.apps.audit.remove(0);
        }
        self.apps.audit.push(event);
    }

    pub(super) fn apps_toggle_untrusted(&mut self, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.allow_untrusted = !self.apps.allow_untrusted;
        self.apps.validation_report = None;
        self.apps.report_error = None;
        cx.notify();
    }

    pub(super) fn apps_toggle_force(&mut self, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.force = !self.apps.force;
        self.apps.validation_report = None;
        self.apps.report_error = None;
        cx.notify();
    }

    pub(super) fn apps_validate_package(&mut self, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.error = None;
        self.apps.notice = None;
        self.apps.report_error = None;
        let raw = apps_input_value(self.apps.package_path_input.as_ref(), cx);
        self.apps.package_path = raw.trim().to_owned();
        let path = match validate_absolute_path("组件包路径", &raw) {
            Ok(path) => path,
            Err(error) => {
                self.fail_apps_report(error);
                cx.notify();
                return;
            }
        };
        let allow_untrusted = self.apps.allow_untrusted;
        self.apps.busy = true;
        if self.apps.preview {
            let manifest = preview_candidate_manifest(&self.apps.installed, &path);
            let report = preview_validation_report(manifest, allow_untrusted);
            let valid = report.valid;
            let summary = validation_report_summary(&report);
            self.apps.validation_report = Some(report);
            self.apps.install_result = None;
            self.apps.busy = false;
            if valid {
                self.succeed_apps(format!("预览模式：{summary}（仅内存）"));
            } else {
                self.fail_apps_report(format!("组件包验证失败：{summary}"));
            }
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.apps.busy = false;
            self.fail_apps_report("当前工作区不可用，无法验证组件包。");
            cx.notify();
            return;
        };
        let policy = component_trust_policy(allow_untrusted);
        match runtime
            .component_validate_package_blocking(ComponentPackageSource::Path(&path), policy)
        {
            Ok(report) => {
                let valid = report.valid;
                let summary = validation_report_summary(&report);
                let error = report_error_message(&report);
                self.apps.validation_report = Some(report);
                self.apps.install_result = None;
                if valid {
                    self.succeed_apps(format!("组件包验证通过：{summary}"));
                } else {
                    self.fail_apps_report(
                        error.unwrap_or_else(|| "组件包未通过只读验证".to_owned()),
                    );
                }
            }
            Err(error) => {
                self.fail_apps_report(format!("验证组件包失败 ({}): {error}", error.code()));
            }
        }
        self.apps.busy = false;
        cx.notify();
    }

    pub(super) fn apps_install_package(&mut self, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.error = None;
        self.apps.notice = None;
        self.apps.report_error = None;
        let raw = apps_input_value(self.apps.package_path_input.as_ref(), cx);
        self.apps.package_path = raw.trim().to_owned();
        let path = match validate_absolute_path("组件包路径", &raw) {
            Ok(path) => path,
            Err(error) => {
                self.fail_apps_report(error);
                cx.notify();
                return;
            }
        };
        let allow_untrusted = self.apps.allow_untrusted;
        let force = self.apps.force;
        self.apps.busy = true;
        if self.apps.preview {
            let manifest = preview_candidate_manifest(&self.apps.installed, &path);
            let component_id = manifest.id.clone();
            let version = manifest.version.clone();
            let report = preview_validation_report(manifest.clone(), allow_untrusted);
            let result = self.apps.apply_preview_install(manifest, allow_untrusted);
            let summary = install_result_summary(&result);
            self.apps.validation_report = Some(report);
            self.apps.install_result = Some(result);
            self.apps.update_checks.clear();
            self.push_preview_audit(audit_event(
                ComponentAuditOperation::Install,
                ComponentAuditOutcome::Success,
                Some(&component_id),
                Some(&version),
                None,
                None,
                allow_untrusted,
            ));
            self.apps.busy = false;
            self.succeed_apps(format!(
                "预览模式：{summary}（允许未签名：{}；强制版本：{}；仅内存）",
                if allow_untrusted { "是" } else { "否" },
                if force { "是" } else { "否" }
            ));
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.apps.busy = false;
            self.fail_apps_report("当前工作区不可用，无法安装组件包。");
            cx.notify();
            return;
        };
        let policy = component_trust_policy(allow_untrusted);
        let validation = match runtime
            .component_validate_package_blocking(ComponentPackageSource::Path(&path), policy)
        {
            Ok(report) => report,
            Err(error) => {
                self.apps.busy = false;
                self.fail_apps_report(format!("安装前验证组件包失败 ({}): {error}", error.code()));
                cx.notify();
                return;
            }
        };
        if !validation.valid {
            let error = report_error_message(&validation)
                .unwrap_or_else(|| "组件包未通过验证，已拒绝安装".to_owned());
            self.apps.validation_report = Some(validation);
            self.apps.install_result = None;
            self.apps.busy = false;
            self.fail_apps_report(error);
            cx.notify();
            return;
        }
        let options = ComponentInstallOptions::default()
            .with_force(force)
            .with_allow_untrusted(allow_untrusted);
        match runtime.component_install_blocking(&path, options) {
            Ok(result) => {
                let summary = install_result_summary(&result);
                self.apps.validation_report = Some(validation);
                self.apps.install_result = Some(result);
                self.apps.update_checks.clear();
                match self.apps.reload_from_runtime(&runtime) {
                    Ok(()) => self.succeed_apps(summary),
                    Err(error) => self.fail_apps(format!("{summary}，但刷新列表失败：{error}")),
                }
            }
            Err(error) => {
                let _ = self.apps.reload_from_runtime(&runtime);
                self.apps.validation_report = Some(validation);
                self.apps.install_result = None;
                self.fail_apps_report(format!("安装组件包失败 ({}): {error}", error.code()));
            }
        }
        self.apps.busy = false;
        cx.notify();
    }

    pub(super) fn apps_request_remove(&mut self, component_id: String, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.remove_confirm = Some(component_id);
        cx.notify();
    }

    pub(super) fn apps_cancel_remove(&mut self, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.remove_confirm = None;
        cx.notify();
    }

    pub(super) fn apps_confirm_remove(&mut self, component_id: String, cx: &mut Context<Self>) {
        if self.apps.busy || self.apps.remove_confirm.as_deref() != Some(component_id.as_str()) {
            return;
        }
        self.apps.busy = true;
        self.apps.error = None;
        self.apps.notice = None;
        if self.apps.preview {
            let removed = self
                .apps
                .installed
                .iter()
                .position(|component| component.component_id == component_id);
            let version = removed
                .and_then(|index| self.apps.installed[index].current.as_ref())
                .map(|release| release.manifest.version.clone());
            if let Some(index) = removed {
                self.apps.installed.remove(index);
            }
            self.apps.remove_confirm = None;
            self.apps.update_checks.clear();
            self.push_preview_audit(audit_event(
                ComponentAuditOperation::Remove,
                ComponentAuditOutcome::Success,
                Some(&component_id),
                version.as_deref(),
                None,
                None,
                false,
            ));
            self.apps.busy = false;
            self.succeed_apps(format!(
                "预览模式：已{}组件 {component_id}（仅内存）",
                if removed.is_some() {
                    "移除"
                } else {
                    "确认移除"
                }
            ));
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.apps.busy = false;
            self.apps.remove_confirm = None;
            self.fail_apps("当前工作区不可用，无法移除组件。");
            cx.notify();
            return;
        };
        match runtime.component_remove_blocking(&component_id) {
            Ok(result) => {
                let message = if result.removed {
                    format!("已移除组件 {}", result.component_id)
                } else {
                    format!("组件 {} 已不存在，无需重复移除", result.component_id)
                };
                self.apps.remove_confirm = None;
                self.apps.update_checks.clear();
                match self.apps.reload_from_runtime(&runtime) {
                    Ok(()) => self.succeed_apps(message),
                    Err(error) => self.fail_apps(format!("{message}，但刷新列表失败：{error}")),
                }
            }
            Err(error) => {
                self.apps.remove_confirm = None;
                let _ = self.apps.reload_from_runtime(&runtime);
                self.fail_apps(format!("移除组件失败 ({}): {error}", error.code()));
            }
        }
        self.apps.busy = false;
        cx.notify();
    }

    pub(super) fn apps_rollback_component(&mut self, component_id: String, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.busy = true;
        self.apps.error = None;
        self.apps.notice = None;
        if self.apps.preview {
            let Some(index) = self
                .apps
                .installed
                .iter()
                .position(|component| component.component_id == component_id)
            else {
                self.apps.busy = false;
                self.fail_apps(format!(
                    "STORE_COMPONENT_NOT_FOUND: 未找到组件 {component_id}"
                ));
                cx.notify();
                return;
            };
            let Some(previous) = self.apps.installed[index].previous.clone() else {
                self.apps.busy = false;
                self.fail_apps(format!(
                    "STORE_ROLLBACK_UNAVAILABLE: 组件 {component_id} 没有可回滚版本"
                ));
                cx.notify();
                return;
            };
            let current = self.apps.installed[index].current.replace(previous);
            self.apps.installed[index].previous = current;
            self.apps.installed[index].rollback_available =
                self.apps.installed[index].previous.is_some();
            let version = self.apps.installed[index]
                .current
                .as_ref()
                .map(|release| release.manifest.version.clone());
            self.apps.update_checks.clear();
            self.push_preview_audit(audit_event(
                ComponentAuditOperation::Rollback,
                ComponentAuditOutcome::Success,
                Some(&component_id),
                version.as_deref(),
                None,
                None,
                false,
            ));
            self.apps.busy = false;
            self.succeed_apps(format!(
                "预览模式：组件 {component_id} 已回滚到 {}（仅内存）",
                version.as_deref().unwrap_or("上一版本")
            ));
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.apps.busy = false;
            self.fail_apps("当前工作区不可用，无法回滚组件。");
            cx.notify();
            return;
        };
        match runtime.component_rollback_blocking(&component_id) {
            Ok(status) => {
                let version = status
                    .current
                    .as_ref()
                    .map(|release| release.manifest.version.as_str())
                    .unwrap_or("上一版本");
                let message = format!("组件 {component_id} 已回滚到 {version}");
                self.apps.update_checks.clear();
                match self.apps.reload_from_runtime(&runtime) {
                    Ok(()) => self.succeed_apps(message),
                    Err(error) => self.fail_apps(format!("{message}，但刷新列表失败：{error}")),
                }
            }
            Err(error) => {
                let _ = self.apps.reload_from_runtime(&runtime);
                self.fail_apps(format!("回滚组件失败 ({}): {error}", error.code()));
            }
        }
        self.apps.busy = false;
        cx.notify();
    }

    pub(super) fn apps_recover_components(&mut self, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.busy = true;
        self.apps.error = None;
        self.apps.notice = None;
        if self.apps.preview {
            let report = ComponentRecoveryResult {
                staging_directories_removed: 1,
                orphan_releases_removed: 2,
                trash_entries_removed: 1,
                orphan_components_removed: 0,
                temporary_state_files_removed: 2,
            };
            self.push_preview_audit(audit_event(
                ComponentAuditOperation::Recover,
                ComponentAuditOutcome::Success,
                None,
                None,
                None,
                None,
                false,
            ));
            self.apps.busy = false;
            self.succeed_apps(format!(
                "预览模式：已模拟组件恢复清理（{} 项临时残留，仅内存）",
                recovery_result_total(&report)
            ));
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.apps.busy = false;
            self.fail_apps("当前工作区不可用，无法执行组件恢复清理。");
            cx.notify();
            return;
        };
        match runtime.component_recover_blocking() {
            Ok(result) => {
                let message = format!(
                    "组件恢复清理完成，共清理 {} 项残留",
                    recovery_result_total(&result)
                );
                match self.apps.reload_from_runtime(&runtime) {
                    Ok(()) => self.succeed_apps(message),
                    Err(error) => self.fail_apps(format!("{message}，但刷新列表失败：{error}")),
                }
            }
            Err(error) => {
                let _ = self.apps.reload_from_runtime(&runtime);
                self.fail_apps(format!("组件恢复清理失败 ({}): {error}", error.code()));
            }
        }
        self.apps.busy = false;
        cx.notify();
    }

    pub(super) fn apps_check_updates(&mut self, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.error = None;
        self.apps.notice = None;
        self.apps.update_error = None;
        let raw = apps_input_value(self.apps.index_path_input.as_ref(), cx);
        self.apps.index_path = raw.trim().to_owned();
        let path = match validate_absolute_path("更新索引路径", &raw) {
            Ok(path) => path,
            Err(error) => {
                self.apps.update_error = Some(error.clone());
                self.fail_apps(error);
                cx.notify();
                return;
            }
        };
        self.apps.busy = true;
        if self.apps.preview {
            self.apps.update_checks = preview_update_checks();
            let count = self.apps.update_checks.len();
            self.apps.busy = false;
            self.succeed_apps(format!(
                "预览模式：已模拟离线更新检查，共 {count} 项结果（仅内存，未读取文件）"
            ));
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.apps.busy = false;
            let error = "当前工作区不可用，无法检查组件更新。".to_owned();
            self.apps.update_error = Some(error.clone());
            self.fail_apps(error);
            cx.notify();
            return;
        };
        let expected = runtime
            .paths()
            .data_dir
            .join("components")
            .join(COMPONENT_INDEX_FILE_NAME);
        let result = if path == expected {
            runtime
                .component_check_updates_blocking()
                .map_err(|error| format!("{}: {error}", error.code()))
        } else {
            read_index_manifests(&path).and_then(|manifests| {
                runtime
                    .component_check_updates_for_manifests_blocking(&manifests)
                    .map_err(|error| format!("{}: {error}", error.code()))
            })
        };
        match result {
            Ok(checks) => {
                let count = checks.len();
                self.apps.update_checks = checks;
                self.succeed_apps(format!("离线更新检查完成，共 {count} 项结果（未访问网络）"));
            }
            Err(error) => {
                self.apps.update_checks.clear();
                self.apps.update_error = Some(error.clone());
                self.fail_apps(format!("离线更新检查失败：{error}"));
            }
        }
        self.apps.busy = false;
        cx.notify();
    }

    pub(super) fn apps_add_trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.error = None;
        self.apps.notice = None;
        self.apps.trust_error = None;
        self.apps.trust_notice = None;
        let key_id_raw = apps_input_value(self.apps.trust_id_input.as_ref(), cx);
        let public_key_raw = apps_input_value(self.apps.trust_public_key_input.as_ref(), cx);
        let encoding_raw = apps_input_value(self.apps.trust_encoding_input.as_ref(), cx);
        let remark_raw = apps_input_value(self.apps.trust_remark_input.as_ref(), cx);
        let fields = match validate_trust_add_fields(
            &key_id_raw,
            &public_key_raw,
            &encoding_raw,
            &remark_raw,
        ) {
            Ok(fields) => fields,
            Err(error) => {
                self.fail_trust(error, cx);
                return;
            }
        };
        self.apps.busy = true;
        if self.apps.preview {
            if self
                .apps
                .trust
                .keys
                .iter()
                .any(|key| key.key_id == fields.key_id)
                || self
                    .apps
                    .trust
                    .revocations
                    .iter()
                    .any(|revocation| revocation.key_id == fields.key_id)
            {
                self.apps.busy = false;
                self.fail_trust(
                    format!("TRUST_DUPLICATE_KEY: 公钥 ID {} 已存在", fields.key_id),
                    cx,
                );
                return;
            }
            self.apps.trust.keys.push(ComponentTrustedKey {
                key_id: fields.key_id.clone(),
                public_key: fields.public_key.clone(),
                public_key_encoding: fields.encoding.to_owned(),
                note: fields.note.clone(),
            });
            self.push_preview_audit(audit_event(
                ComponentAuditOperation::TrustAdd,
                ComponentAuditOutcome::Success,
                None,
                None,
                Some(&fields.key_id),
                None,
                false,
            ));
            self.clear_apps_trust_add_inputs(window, cx);
            self.apps.busy = false;
            self.succeed_trust(
                format!("预览模式：已添加信任公钥 {}（仅内存）", fields.key_id),
                cx,
            );
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.apps.busy = false;
            self.fail_trust("当前工作区不可用，无法添加信任公钥。", cx);
            return;
        };
        match runtime.component_trust_add_blocking(
            &fields.key_id,
            &fields.public_key,
            fields.note.as_deref(),
        ) {
            Ok(registry) => {
                self.apps.trust = registry;
                let message = format!("已添加信任公钥 {}", fields.key_id);
                self.clear_apps_trust_add_inputs(window, cx);
                match self.apps.reload_from_runtime(&runtime) {
                    Ok(()) => self.succeed_trust(message, cx),
                    Err(error) => {
                        self.apps.busy = false;
                        self.fail_trust(format!("{message}，但刷新列表失败：{error}"), cx);
                    }
                }
            }
            Err(error) => {
                self.apps.busy = false;
                self.fail_trust(format!("添加信任公钥失败 ({}): {error}", error.code()), cx);
            }
        }
        self.apps.busy = false;
    }

    pub(super) fn apps_revoke_trust(&mut self, key_id: String, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.error = None;
        self.apps.notice = None;
        self.apps.trust_error = None;
        self.apps.trust_notice = None;
        let reason_raw = apps_input_value(self.apps.trust_revoke_reason_input.as_ref(), cx);
        let reason = match validate_optional_text("吊销原因", &reason_raw, MAX_TRUST_REASON_BYTES)
        {
            Ok(reason) => reason,
            Err(error) => {
                self.fail_trust(error, cx);
                return;
            }
        };
        self.apps.busy = true;
        if self.apps.preview {
            if !self
                .apps
                .trust
                .revocations
                .iter()
                .any(|revocation| revocation.key_id == key_id)
            {
                self.apps.trust.revocations.push(ComponentTrustRevocation {
                    key_id: key_id.clone(),
                    revoked_at: unix_seconds(),
                    reason: reason.clone(),
                });
            }
            self.push_preview_audit(audit_event(
                ComponentAuditOperation::TrustRevoke,
                ComponentAuditOutcome::Success,
                None,
                None,
                Some(&key_id),
                None,
                false,
            ));
            self.apps.busy = false;
            self.succeed_trust(format!("预览模式：已吊销公钥 {key_id}（仅内存）"), cx);
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.apps.busy = false;
            self.fail_trust("当前工作区不可用，无法吊销信任公钥。", cx);
            return;
        };
        match runtime.component_trust_revoke_blocking(&key_id, reason.as_deref()) {
            Ok(registry) => {
                self.apps.trust = registry;
                let message = format!("已吊销信任公钥 {key_id}");
                match self.apps.reload_from_runtime(&runtime) {
                    Ok(()) => self.succeed_trust(message, cx),
                    Err(error) => {
                        self.apps.busy = false;
                        self.fail_trust(format!("{message}，但刷新列表失败：{error}"), cx);
                    }
                }
            }
            Err(error) => {
                self.apps.busy = false;
                self.fail_trust(format!("吊销信任公钥失败 ({}): {error}", error.code()), cx);
            }
        }
        self.apps.busy = false;
    }

    pub(super) fn apps_remove_trust(&mut self, key_id: String, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.error = None;
        self.apps.notice = None;
        self.apps.trust_error = None;
        self.apps.trust_notice = None;
        self.apps.busy = true;
        if self.apps.preview {
            let before = self.apps.trust.keys.len();
            self.apps.trust.keys.retain(|key| key.key_id != key_id);
            self.apps
                .trust
                .revocations
                .retain(|revocation| revocation.key_id != key_id);
            self.push_preview_audit(audit_event(
                ComponentAuditOperation::TrustRemove,
                ComponentAuditOutcome::Success,
                None,
                None,
                Some(&key_id),
                None,
                false,
            ));
            self.apps.busy = false;
            self.succeed_trust(
                format!(
                    "预览模式：已{}公钥 {key_id}（仅内存）",
                    if self.apps.trust.keys.len() < before {
                        "移除"
                    } else {
                        "确认移除"
                    }
                ),
                cx,
            );
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.apps.busy = false;
            self.fail_trust("当前工作区不可用，无法移除信任公钥。", cx);
            return;
        };
        match runtime.component_trust_remove_blocking(&key_id) {
            Ok(registry) => {
                self.apps.trust = registry;
                let message = format!("已移除信任公钥 {key_id}");
                match self.apps.reload_from_runtime(&runtime) {
                    Ok(()) => self.succeed_trust(message, cx),
                    Err(error) => {
                        self.apps.busy = false;
                        self.fail_trust(format!("{message}，但刷新列表失败：{error}"), cx);
                    }
                }
            }
            Err(error) => {
                self.apps.busy = false;
                self.fail_trust(format!("移除信任公钥失败 ({}): {error}", error.code()), cx);
            }
        }
        self.apps.busy = false;
    }

    pub(super) fn apps_export_trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.error = None;
        self.apps.notice = None;
        self.apps.trust_error = None;
        self.apps.trust_notice = None;
        self.apps.busy = true;
        let exported = if self.apps.preview {
            serde_json::to_string_pretty(&self.apps.trust)
                .map_err(|error| format!("序列化预览信任注册表失败：{error}"))
        } else if let Some(runtime) = self.open_runtime() {
            runtime
                .component_trust_export_blocking()
                .map_err(|error| format!("导出信任注册表失败 ({}): {error}", error.code()))
        } else {
            Err("当前工作区不可用，无法导出信任注册表。".to_owned())
        };
        match exported {
            Ok(json) => {
                if let Some(input) = &self.apps.trust_json_input {
                    input.update(cx, |state, cx| state.set_value(json.clone(), window, cx));
                }
                cx.write_to_clipboard(ClipboardItem::new_string(json));
                self.apps.busy = false;
                self.succeed_trust(
                    format!(
                        "{}信任注册表 JSON 已填充并复制到剪贴板（仅包含公钥与吊销元数据）",
                        if self.apps.preview {
                            "预览模式："
                        } else {
                            ""
                        }
                    ),
                    cx,
                );
            }
            Err(error) => {
                self.apps.busy = false;
                self.fail_trust(error, cx);
            }
        }
    }

    pub(super) fn apps_import_trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.error = None;
        self.apps.notice = None;
        self.apps.trust_error = None;
        self.apps.trust_notice = None;
        let json = apps_textarea_value(self.apps.trust_json_input.as_ref(), cx);
        let trimmed = json.trim();
        if trimmed.is_empty() {
            self.fail_trust("请粘贴要导入的信任注册表 JSON。", cx);
            return;
        }
        if trimmed.len() > MAX_TRUST_JSON_BYTES {
            self.fail_trust("信任 JSON 超过 1 MiB 上限。", cx);
            return;
        }
        if trimmed
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
        {
            self.fail_trust("信任 JSON 不允许包含换行以外的控制字符。", cx);
            return;
        }
        self.apps.busy = true;
        if self.apps.preview {
            match merge_preview_trust(&self.apps.trust, trimmed) {
                Ok(next) => {
                    let added = next.keys.len().saturating_sub(self.apps.trust.keys.len());
                    self.apps.trust = next;
                    self.push_preview_audit(audit_event(
                        ComponentAuditOperation::TrustImport,
                        ComponentAuditOutcome::Success,
                        None,
                        None,
                        None,
                        None,
                        false,
                    ));
                    if let Some(input) = &self.apps.trust_json_input {
                        input.update(cx, |state, cx| state.set_value("", window, cx));
                    }
                    self.apps.busy = false;
                    self.succeed_trust(format!("预览模式：已导入 {added} 个公钥（仅内存）"), cx);
                }
                Err(error) => {
                    self.apps.busy = false;
                    self.fail_trust(error, cx);
                }
            }
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.apps.busy = false;
            self.fail_trust("当前工作区不可用，无法导入信任注册表。", cx);
            return;
        };
        match runtime.component_trust_import_blocking(trimmed) {
            Ok(registry) => {
                let added = registry
                    .keys
                    .len()
                    .saturating_sub(self.apps.trust.keys.len());
                self.apps.trust = registry;
                if let Some(input) = &self.apps.trust_json_input {
                    input.update(cx, |state, cx| state.set_value("", window, cx));
                }
                let message = format!("已导入 {added} 个信任公钥");
                match self.apps.reload_from_runtime(&runtime) {
                    Ok(()) => self.succeed_trust(message, cx),
                    Err(error) => {
                        self.apps.busy = false;
                        self.fail_trust(format!("{message}，但刷新列表失败：{error}"), cx);
                    }
                }
            }
            Err(error) => {
                self.apps.busy = false;
                self.fail_trust(
                    format!("导入信任注册表失败 ({}): {error}", error.code()),
                    cx,
                );
            }
        }
        self.apps.busy = false;
    }

    fn fail_trust(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.apps.trust_error = Some(message.clone());
        self.apps.trust_notice = None;
        self.fail_apps(message);
        cx.notify();
    }

    fn succeed_trust(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.apps.trust_notice = Some(message.clone());
        self.apps.trust_error = None;
        self.succeed_apps(message);
        cx.notify();
    }

    pub(super) fn apps_request_audit_clear(&mut self, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.audit_clear_confirm = true;
        cx.notify();
    }

    pub(super) fn apps_cancel_audit_clear(&mut self, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.audit_clear_confirm = false;
        cx.notify();
    }

    pub(super) fn apps_confirm_audit_clear(&mut self, cx: &mut Context<Self>) {
        if self.apps.busy || !self.apps.audit_clear_confirm {
            return;
        }
        self.apps.error = None;
        self.apps.notice = None;
        self.apps.audit_error = None;
        self.apps.audit_notice = None;
        self.apps.busy = true;
        if self.apps.preview {
            let cleared = self.apps.audit.len();
            self.apps.audit.clear();
            self.apps.audit_clear_confirm = false;
            self.apps.busy = false;
            self.succeed_audit(
                format!("预览模式：已清空 {cleared} 条组件审计（仅内存）"),
                cx,
            );
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.apps.busy = false;
            self.fail_audit("当前工作区不可用，无法清空组件审计。", cx);
            return;
        };
        match runtime.component_clear_audit_blocking() {
            Ok(cleared) => {
                self.apps.audit_clear_confirm = false;
                let message = format!("已清空 {cleared} 条组件审计记录");
                match self.apps.reload_from_runtime(&runtime) {
                    Ok(()) => self.succeed_audit(message, cx),
                    Err(error) => {
                        self.apps.busy = false;
                        self.fail_audit(format!("{message}，但刷新列表失败：{error}"), cx);
                    }
                }
            }
            Err(error) => {
                self.apps.busy = false;
                self.fail_audit(format!("清空组件审计失败 ({}): {error}", error.code()), cx);
            }
        }
        self.apps.busy = false;
    }

    pub(super) fn apps_copy_audit(&mut self, cx: &mut Context<Self>) {
        let json = match build_audit_export_json(&self.apps.audit) {
            Ok(json) => json,
            Err(error) => {
                self.fail_audit(format!("生成脱敏审计 JSON 失败：{error}"), cx);
                return;
            }
        };
        cx.write_to_clipboard(ClipboardItem::new_string(json.clone()));
        self.apps.last_audit_export_json = Some(json);
        self.apps.audit_error = None;
        self.apps.audit_notice = Some(format!(
            "已复制 {} 条脱敏审计记录到剪贴板",
            self.apps.audit.len()
        ));
        self.apps.error = None;
        self.apps.notice = self.apps.audit_notice.clone();
        self.model.activity = self.apps.notice.clone().unwrap_or_default();
        cx.notify();
    }

    pub(super) fn apps_export_audit(&mut self, cx: &mut Context<Self>) {
        if self.apps.busy {
            return;
        }
        self.apps.error = None;
        self.apps.notice = None;
        self.apps.audit_error = None;
        self.apps.audit_notice = None;
        let raw = apps_input_value(self.apps.audit_export_path_input.as_ref(), cx);
        self.apps.audit_export_path = raw.trim().to_owned();
        let path = match validate_absolute_path("审计导出路径", &raw) {
            Ok(path) => path,
            Err(error) => {
                self.fail_audit(error, cx);
                return;
            }
        };
        let json = match build_audit_export_json(&self.apps.audit) {
            Ok(json) => json,
            Err(error) => {
                self.fail_audit(format!("生成脱敏审计 JSON 失败：{error}"), cx);
                return;
            }
        };
        self.apps.last_audit_export_json = Some(json.clone());
        if self.apps.preview {
            self.apps.audit_notice = Some(format!(
                "预览模式：已模拟导出 {} 条脱敏审计记录到 {}（未写入磁盘）",
                self.apps.audit.len(),
                path.display()
            ));
            self.apps.notice = self.apps.audit_notice.clone();
            self.apps.error = None;
            self.model.activity = self.apps.notice.clone().unwrap_or_default();
            cx.notify();
            return;
        }
        self.apps.busy = true;
        match write_new_private_file(&path, json.as_bytes()) {
            Ok(()) => {
                self.apps.busy = false;
                self.succeed_audit(
                    format!(
                        "已导出 {} 条脱敏审计记录到 {}（目标不存在时创建，不覆盖已有文件）",
                        self.apps.audit.len(),
                        path.display()
                    ),
                    cx,
                );
            }
            Err(error) => {
                self.apps.busy = false;
                self.fail_audit(error, cx);
            }
        }
    }

    fn fail_audit(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.apps.audit_error = Some(message.clone());
        self.apps.audit_notice = None;
        self.fail_apps(message);
        cx.notify();
    }

    fn succeed_audit(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.apps.audit_notice = Some(message.clone());
        self.apps.audit_error = None;
        self.succeed_apps(message);
        cx.notify();
    }
}

impl AppsWorkbench {
    fn apply_preview_install(
        &mut self,
        manifest: ComponentManifestInfo,
        allow_untrusted: bool,
    ) -> ComponentInstallResult {
        let now = unix_seconds();
        let release = preview_release_from_manifest(manifest, now);
        let status = if let Some(existing) = self
            .installed
            .iter_mut()
            .find(|status| status.component_id == release.manifest.id)
        {
            existing.previous = existing.current.replace(release);
            existing.name = existing
                .current
                .as_ref()
                .map(|current| current.manifest.name.clone());
            existing.rollback_available = existing.previous.is_some();
            existing.clone()
        } else {
            let status = ComponentStatusView {
                component_id: release.manifest.id.clone(),
                name: Some(release.manifest.name.clone()),
                current: Some(release),
                previous: None,
                rollback_available: false,
            };
            self.installed.push(status.clone());
            status
        };
        ComponentInstallResult {
            status,
            untrusted_override: allow_untrusted,
        }
    }
}

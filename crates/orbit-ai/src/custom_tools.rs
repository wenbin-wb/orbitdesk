use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};

use crate::error::{AiError, AiResult};
use crate::tools::{ToolAuditAction, ToolAuditEvent, ToolDefinition, ToolPolicyOverride, ToolRisk};

pub const CUSTOM_TOOL_REGISTRY_VERSION: u32 = 1;
pub const TOOL_AUDIT_LOG_VERSION: u32 = 1;
pub const MAX_CUSTOM_TOOLS: usize = 64;
pub const MAX_CUSTOM_TOOL_JSON_BYTES: usize = 512 * 1024;
pub const MAX_TOOL_AUDIT_EVENTS: usize = 500;
const RESERVED_BUILTIN_TOOL_IDS: [&str; 2] = ["get_current_host", "read_terminal_context"];
const MAX_CUSTOM_TOOL_DESCRIPTION_CHARS: usize = 500;
const MAX_CUSTOM_TOOL_TEMPLATE_CHARS: usize = 4_096;
const MAX_CUSTOM_TOOL_PARAMETERS: usize = 32;
const MAX_CUSTOM_TOOL_SCHEMA_BYTES: usize = 64 * 1024;
const MIN_CUSTOM_TOOL_OUTPUT_CHARS: usize = 256;
const MAX_CUSTOM_TOOL_OUTPUT_CHARS: usize = 1_000_000;
const DEFAULT_CUSTOM_TOOL_OUTPUT_CHARS: usize = 64_000;
const DEFAULT_CUSTOM_TOOL_TIMEOUT_SECS: u64 = 30;
const MAX_CUSTOM_TOOL_TIMEOUT_SECS: u64 = 300;
const MAX_ARGUMENT_STRING_CHARS: usize = 4_096;
const MAX_RENDERED_COMMAND_CHARS: usize = 256 * 1024;
const MAX_AUDIT_EXPORT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomToolShell {
    Posix,
    Windows,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CustomToolTemplate {
    pub id: String,
    pub name: String,
    pub description: String,
    pub parameters: Value,
    pub command_template: String,
    pub output_limit_chars: usize,
    pub timeout_secs: u64,
    pub risk: ToolRisk,
    pub force_approval: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomToolTemplateWire {
    id: String,
    name: String,
    description: String,
    parameters: Value,
    command_template: String,
    output_limit_chars: usize,
    timeout_secs: u64,
    risk: ToolRisk,
    force_approval: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomToolDocumentWire {
    version: u32,
    tool: CustomToolTemplateWire,
}

impl CustomToolTemplate {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: Value,
        command_template: impl Into<String>,
    ) -> AiResult<Self> {
        let command_template = command_template.into();
        let inferred = inferred_minimum_risk(&command_template);
        let template = Self {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            parameters,
            command_template,
            output_limit_chars: DEFAULT_CUSTOM_TOOL_OUTPUT_CHARS,
            timeout_secs: DEFAULT_CUSTOM_TOOL_TIMEOUT_SECS,
            risk: inferred,
            force_approval: true,
        };
        template.validated()
    }

    pub fn with_risk(mut self, risk: ToolRisk) -> AiResult<Self> {
        self.risk = risk;
        if risk == ToolRisk::High {
            self.force_approval = true;
        }
        self.validated()
    }

    pub fn with_force_approval(mut self, force_approval: bool) -> AiResult<Self> {
        self.force_approval = force_approval;
        self.validated()
    }

    pub fn with_output_limit(mut self, output_limit_chars: usize) -> AiResult<Self> {
        self.output_limit_chars = output_limit_chars;
        self.validated()
    }

    pub fn with_timeout_secs(mut self, timeout_secs: u64) -> AiResult<Self> {
        self.timeout_secs = timeout_secs;
        self.validated()
    }

    pub const fn requires_approval(&self) -> bool {
        self.force_approval || !matches!(self.risk, ToolRisk::Low)
    }

    pub fn validate(&self) -> AiResult<()> {
        validate_identifier("custom tool id", &self.id, 64)?;
        if RESERVED_BUILTIN_TOOL_IDS
            .iter()
            .any(|reserved| self.id.eq_ignore_ascii_case(reserved))
        {
            return Err(AiError::InvalidCustomTool(format!(
                "custom tool id '{}' conflicts with a built-in tool",
                self.id
            )));
        }
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err(AiError::InvalidCustomTool(
                "custom tool name must contain 1 to 80 non-control characters".to_owned(),
            ));
        }
        let description = self.description.trim();
        if description.is_empty()
            || description.chars().count() > MAX_CUSTOM_TOOL_DESCRIPTION_CHARS
            || description
                .chars()
                .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
        {
            return Err(AiError::InvalidCustomTool(format!(
                "custom tool description must contain 1 to {MAX_CUSTOM_TOOL_DESCRIPTION_CHARS} characters"
            )));
        }
        if !(MIN_CUSTOM_TOOL_OUTPUT_CHARS..=MAX_CUSTOM_TOOL_OUTPUT_CHARS)
            .contains(&self.output_limit_chars)
        {
            return Err(AiError::InvalidCustomTool(format!(
                "output limit must be between {MIN_CUSTOM_TOOL_OUTPUT_CHARS} and {MAX_CUSTOM_TOOL_OUTPUT_CHARS} characters"
            )));
        }
        if !(1..=MAX_CUSTOM_TOOL_TIMEOUT_SECS).contains(&self.timeout_secs) {
            return Err(AiError::InvalidCustomTool(format!(
                "timeout must be between 1 and {MAX_CUSTOM_TOOL_TIMEOUT_SECS} seconds"
            )));
        }
        let minimum_risk = inferred_minimum_risk(&self.command_template);
        if risk_rank(self.risk) < risk_rank(minimum_risk) {
            return Err(AiError::InvalidCustomTool(format!(
                "command '{}' must use at least {} risk",
                executable_name(&self.command_template).unwrap_or("unknown"),
                minimum_risk.label()
            )));
        }
        if matches!(self.risk, ToolRisk::Low) {
            return Err(AiError::InvalidCustomTool(
                "custom tools must use medium or high risk and require approval".to_owned(),
            ));
        }
        if self.risk == ToolRisk::High && !self.force_approval {
            return Err(AiError::InvalidCustomTool(
                "high-risk custom tools must set force_approval=true".to_owned(),
            ));
        }
        let schema = validate_parameter_schema(&self.parameters)?;
        validate_command_template(&self.command_template, &schema)?;
        Ok(())
    }

    fn validated(self) -> AiResult<Self> {
        self.validate()?;
        Ok(self)
    }

    pub fn render_command(&self, arguments: &Value) -> AiResult<String> {
        self.render_command_for_shell(arguments, CustomToolShell::Posix)
    }

    pub fn render_command_for_shell(
        &self,
        arguments: &Value,
        shell: CustomToolShell,
    ) -> AiResult<String> {
        self.validate()?;
        if shell == CustomToolShell::Windows {
            return Err(AiError::InvalidCustomTool(
                "Windows shell rendering is disabled; custom tool templates support POSIX shells only"
                    .to_owned(),
            ));
        }
        let schema = validate_parameter_schema(&self.parameters)?;
        validate_argument_object(&schema, arguments)?;
        let object = arguments.as_object().ok_or_else(|| {
            AiError::InvalidCustomTool("tool arguments must be a JSON object".to_owned())
        })?;
        let parts = parse_command_template(&self.command_template)?;
        let mut output = String::new();
        for part in parts {
            match part {
                TemplatePart::Literal(literal) => output.push_str(&literal),
                TemplatePart::Placeholder(name) => {
                    let value = object.get(&name).ok_or_else(|| {
                        AiError::InvalidCustomTool(format!(
                            "missing value for template parameter '{name}'"
                        ))
                    })?;
                    let rendered = render_argument(value)?;
                    output.push_str(&rendered);
                }
            }
            if output.chars().count() > MAX_RENDERED_COMMAND_CHARS {
                return Err(AiError::InvalidCustomTool(format!(
                    "rendered command exceeds {MAX_RENDERED_COMMAND_CHARS} characters"
                )));
            }
        }
        Ok(output)
    }

    pub fn render_preview(&self, arguments: &Value) -> AiResult<String> {
        self.render_command(arguments)
    }

    pub fn to_openai_definition(&self) -> AiResult<ToolDefinition> {
        self.validate()?;
        ToolDefinition::new(
            self.id.clone(),
            format!(
                "{}（自定义工具，{}，{}；执行前必须由用户明确批准）",
                self.description.trim(),
                self.risk.label(),
                if self.timeout_secs == 1 {
                    "超时 1 秒".to_owned()
                } else {
                    format!("超时 {} 秒", self.timeout_secs)
                }
            ),
            self.parameters.clone(),
        )
        .map_err(|error| AiError::InvalidCustomTool(error.to_string()))
    }

    pub fn to_json(&self) -> AiResult<String> {
        self.validate()?;
        let document = CustomToolDocumentWire {
            version: CUSTOM_TOOL_REGISTRY_VERSION,
            tool: self.to_wire(),
        };
        let json = serde_json::to_string_pretty(&document)
            .map_err(|error| AiError::Export(error.to_string()))?;
        if json.len() > MAX_CUSTOM_TOOL_JSON_BYTES {
            return Err(AiError::InvalidCustomTool(format!(
                "serialized custom tool exceeds {MAX_CUSTOM_TOOL_JSON_BYTES} bytes"
            )));
        }
        Ok(json)
    }

    pub fn from_json(json: &str) -> AiResult<Self> {
        if json.len() > MAX_CUSTOM_TOOL_JSON_BYTES {
            return Err(AiError::InvalidCustomTool(format!(
                "custom tool JSON exceeds {MAX_CUSTOM_TOOL_JSON_BYTES} bytes"
            )));
        }
        let document: CustomToolDocumentWire = serde_json::from_str(json).map_err(|error| {
            AiError::InvalidCustomTool(format!("invalid custom tool JSON: {error}"))
        })?;
        if document.version != CUSTOM_TOOL_REGISTRY_VERSION {
            return Err(AiError::InvalidCustomTool(format!(
                "unsupported custom tool version {}",
                document.version
            )));
        }
        document.tool.into_template()
    }

    fn to_wire(&self) -> CustomToolTemplateWire {
        CustomToolTemplateWire {
            id: self.id.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            parameters: self.parameters.clone(),
            command_template: self.command_template.clone(),
            output_limit_chars: self.output_limit_chars,
            timeout_secs: self.timeout_secs,
            risk: self.risk,
            force_approval: self.force_approval,
        }
    }
}

impl CustomToolTemplateWire {
    fn into_template(self) -> AiResult<CustomToolTemplate> {
        let template = CustomToolTemplate {
            id: self.id,
            name: self.name,
            description: self.description,
            parameters: self.parameters,
            command_template: self.command_template,
            output_limit_chars: self.output_limit_chars,
            timeout_secs: self.timeout_secs,
            risk: self.risk,
            force_approval: self.force_approval,
        };
        template.validate()?;
        Ok(template)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CustomToolRegistry {
    tools: Vec<CustomToolTemplate>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomToolRegistryWire {
    version: u32,
    tools: Vec<CustomToolTemplateWire>,
}

impl CustomToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_tools(tools: Vec<CustomToolTemplate>) -> AiResult<Self> {
        let registry = Self { tools };
        registry.validate()?;
        Ok(registry)
    }

    pub fn tools(&self) -> &[CustomToolTemplate] {
        &self.tools
    }

    pub fn len(&self) -> usize {
        self.tools.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&CustomToolTemplate> {
        self.tools.iter().find(|tool| tool.id == id)
    }

    pub fn to_openai_definitions(&self) -> AiResult<Vec<ToolDefinition>> {
        self.validate()?;
        self.tools
            .iter()
            .map(CustomToolTemplate::to_openai_definition)
            .collect()
    }

    pub fn policy_overrides(&self) -> BTreeMap<String, ToolPolicyOverride> {
        self.tools
            .iter()
            .map(|tool| {
                (
                    tool.id.clone(),
                    ToolPolicyOverride::new(tool.risk, tool.requires_approval()),
                )
            })
            .collect()
    }

    pub fn upsert(&mut self, template: CustomToolTemplate) -> AiResult<()> {
        template.validate()?;
        let normalized = template.id.to_ascii_lowercase();
        let existing_index = self
            .tools
            .iter()
            .position(|tool| tool.id.eq_ignore_ascii_case(&template.id));
        if let Some(index) = existing_index {
            self.tools[index] = template;
        } else {
            if self.tools.len() >= MAX_CUSTOM_TOOLS {
                return Err(AiError::InvalidCustomTool(format!(
                    "custom tool registry contains more than {MAX_CUSTOM_TOOLS} tools"
                )));
            }
            if self
                .tools
                .iter()
                .any(|tool| tool.id.to_ascii_lowercase() == normalized)
            {
                return Err(AiError::InvalidCustomTool(
                    "duplicate custom tool id".to_owned(),
                ));
            }
            self.tools.push(template);
        }
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.tools.len();
        self.tools.retain(|tool| tool.id != id);
        self.tools.len() != before
    }

    pub fn clear(&mut self) {
        self.tools.clear();
    }

    pub fn validate(&self) -> AiResult<()> {
        if self.tools.len() > MAX_CUSTOM_TOOLS {
            return Err(AiError::InvalidCustomTool(format!(
                "custom tool registry contains more than {MAX_CUSTOM_TOOLS} tools"
            )));
        }
        let mut ids = BTreeSet::new();
        for tool in &self.tools {
            tool.validate()?;
            if !ids.insert(tool.id.to_ascii_lowercase()) {
                return Err(AiError::InvalidCustomTool(format!(
                    "duplicate custom tool id '{}'",
                    tool.id
                )));
            }
        }
        Ok(())
    }

    pub fn to_json(&self) -> AiResult<String> {
        self.validate()?;
        let document = CustomToolRegistryWire {
            version: CUSTOM_TOOL_REGISTRY_VERSION,
            tools: self.tools.iter().map(CustomToolTemplate::to_wire).collect(),
        };
        let json = serde_json::to_string_pretty(&document)
            .map_err(|error| AiError::Export(error.to_string()))?;
        if json.len() > MAX_CUSTOM_TOOL_JSON_BYTES {
            return Err(AiError::InvalidCustomTool(format!(
                "serialized custom tools exceed {MAX_CUSTOM_TOOL_JSON_BYTES} bytes"
            )));
        }
        Ok(json)
    }

    pub fn from_json(json: &str) -> AiResult<Self> {
        if json.len() > MAX_CUSTOM_TOOL_JSON_BYTES {
            return Err(AiError::InvalidCustomTool(format!(
                "custom tools JSON exceeds {MAX_CUSTOM_TOOL_JSON_BYTES} bytes"
            )));
        }
        let document: CustomToolRegistryWire = serde_json::from_str(json).map_err(|error| {
            AiError::InvalidCustomTool(format!("invalid custom tools JSON: {error}"))
        })?;
        if document.version != CUSTOM_TOOL_REGISTRY_VERSION {
            return Err(AiError::InvalidCustomTool(format!(
                "unsupported custom tools version {}",
                document.version
            )));
        }
        let tools = document
            .tools
            .into_iter()
            .map(CustomToolTemplateWire::into_template)
            .collect::<AiResult<Vec<_>>>()?;
        Self::from_tools(tools)
    }
}

pub fn posix_shell_escape(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolAuditLog {
    events: Vec<ToolAuditEvent>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolAuditLogWire {
    version: u32,
    events: Vec<ToolAuditEvent>,
}

impl ToolAuditLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_events(events: Vec<ToolAuditEvent>) -> AiResult<Self> {
        let log = Self { events };
        log.validate()?;
        Ok(log)
    }

    pub fn events(&self) -> &[ToolAuditEvent] {
        &self.events
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn clear(&mut self) {
        self.events.clear();
    }

    pub fn append(&mut self, mut event: ToolAuditEvent) -> AiResult<()> {
        validate_audit_event(&event)?;
        let next = self
            .events
            .last()
            .map(|last| last.sequence.saturating_add(1))
            .unwrap_or(1)
            .max(self.events.len() as u64 + 1);
        event.sequence = next;
        self.events.push(event);
        while self.events.len() > MAX_TOOL_AUDIT_EVENTS {
            self.events.remove(0);
        }
        Ok(())
    }

    pub fn append_all(&mut self, events: impl IntoIterator<Item = ToolAuditEvent>) -> AiResult<()> {
        for event in events {
            self.append(event)?;
        }
        Ok(())
    }

    pub fn validate(&self) -> AiResult<()> {
        if self.events.len() > MAX_TOOL_AUDIT_EVENTS {
            return Err(AiError::InvalidCustomTool(format!(
                "audit log contains more than {MAX_TOOL_AUDIT_EVENTS} events"
            )));
        }
        let mut previous = 0_u64;
        for event in &self.events {
            validate_audit_event(event)?;
            if event.sequence <= previous {
                return Err(AiError::InvalidCustomTool(
                    "audit event sequences must be strictly increasing".to_owned(),
                ));
            }
            previous = event.sequence;
        }
        Ok(())
    }

    pub fn to_json(&self) -> AiResult<String> {
        self.validate()?;
        let document = ToolAuditLogWire {
            version: TOOL_AUDIT_LOG_VERSION,
            events: self.events.clone(),
        };
        let json = audit_export_bounded(&document)?;
        Ok(json)
    }

    pub fn from_json(json: &str) -> AiResult<Self> {
        if json.len() > MAX_AUDIT_EXPORT_BYTES {
            return Err(AiError::InvalidCustomTool(format!(
                "audit JSON exceeds {MAX_AUDIT_EXPORT_BYTES} bytes"
            )));
        }
        let document: ToolAuditLogWire = serde_json::from_str(json)
            .map_err(|error| AiError::InvalidCustomTool(format!("invalid audit JSON: {error}")))?;
        if document.version != TOOL_AUDIT_LOG_VERSION {
            return Err(AiError::InvalidCustomTool(format!(
                "unsupported audit log version {}",
                document.version
            )));
        }
        Self::from_events(document.events)
    }
}

pub fn export_tool_audit_json(events: &[ToolAuditEvent]) -> AiResult<String> {
    let rows = audit_export_rows(events)?;
    let document = json!({
        "version": TOOL_AUDIT_LOG_VERSION,
        "events": rows,
    });
    serde_json::to_string_pretty(&document)
        .map_err(|error| AiError::Export(error.to_string()))
        .and_then(|json| {
            if json.len() > MAX_AUDIT_EXPORT_BYTES {
                Err(AiError::InvalidCustomTool(format!(
                    "audit export exceeds {MAX_AUDIT_EXPORT_BYTES} bytes"
                )))
            } else {
                Ok(json)
            }
        })
}

pub fn export_tool_audit_csv(events: &[ToolAuditEvent]) -> AiResult<String> {
    let rows = audit_export_rows(events)?;
    let mut output = String::from("sequence,timestamp_ms,tool_name,risk,action,scope,call_ref\n");
    for row in rows {
        output.push_str(
            &[
                row.sequence.to_string(),
                row.timestamp_ms.to_string(),
                csv_field(row.tool_name.as_deref().unwrap_or_default()),
                csv_field(row.risk.as_deref().unwrap_or_default()),
                csv_field(&row.action),
                csv_field(row.scope.as_deref().unwrap_or_default()),
                csv_field(row.call_ref.as_deref().unwrap_or_default()),
            ]
            .join(","),
        );
        output.push('\n');
    }
    audit_export_bounded_text(&output)
}

pub fn export_tool_audit_markdown(events: &[ToolAuditEvent]) -> AiResult<String> {
    let rows = audit_export_rows(events)?;
    let mut output = String::from(
        "# AI 工具审计\n\n| 序号 | 时间 (ms) | 工具 | 风险 | 动作 | 范围 | 调用引用 |\n| --- | --- | --- | --- | --- | --- | --- |\n",
    );
    for row in rows {
        output.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} |\n",
            row.sequence,
            row.timestamp_ms,
            markdown_field(row.tool_name.as_deref().unwrap_or("—")),
            markdown_field(row.risk.as_deref().unwrap_or("—")),
            markdown_field(&row.action),
            markdown_field(row.scope.as_deref().unwrap_or("—")),
            markdown_field(row.call_ref.as_deref().unwrap_or("—")),
        ));
    }
    audit_export_bounded_text(&output)
}

#[derive(Debug, Serialize)]
struct AuditExportRow {
    sequence: u64,
    timestamp_ms: i64,
    tool_name: Option<String>,
    risk: Option<String>,
    action: String,
    scope: Option<String>,
    call_ref: Option<String>,
}

fn audit_export_rows(events: &[ToolAuditEvent]) -> AiResult<Vec<AuditExportRow>> {
    if events.len() > MAX_TOOL_AUDIT_EVENTS {
        return Err(AiError::InvalidCustomTool(format!(
            "audit export contains more than {MAX_TOOL_AUDIT_EVENTS} events"
        )));
    }
    let mut rows = Vec::with_capacity(events.len());
    for event in events {
        validate_audit_event(event)?;
        rows.push(AuditExportRow {
            sequence: event.sequence,
            timestamp_ms: event.timestamp_ms,
            tool_name: event.tool_name.as_deref().map(redacted_tool_name),
            risk: event.risk.map(|risk| risk_key(risk).to_owned()),
            action: action_key(event.action).to_owned(),
            scope: event.scope.map(|scope| scope_key(scope).to_owned()),
            call_ref: event
                .call_id
                .as_deref()
                .map(|call_id| format!("call-{}", &sha256_hex(call_id.as_bytes())[..10])),
        });
    }
    Ok(rows)
}

fn validate_audit_event(event: &ToolAuditEvent) -> AiResult<()> {
    if event.sequence == 0 {
        return Err(AiError::InvalidCustomTool(
            "audit event sequence must be positive".to_owned(),
        ));
    }
    if event.timestamp_ms < 0 {
        return Err(AiError::InvalidCustomTool(
            "audit event timestamp must not be negative".to_owned(),
        ));
    }
    if let Some(call_id) = &event.call_id
        && (call_id.trim().is_empty()
            || call_id.chars().count() > 128
            || call_id.chars().any(char::is_control))
    {
        return Err(AiError::InvalidCustomTool(
            "audit call id is invalid".to_owned(),
        ));
    }
    if let Some(tool_name) = &event.tool_name
        && (tool_name.trim().is_empty()
            || tool_name.chars().count() > 128
            || tool_name.chars().any(char::is_control))
    {
        return Err(AiError::InvalidCustomTool(
            "audit tool name is invalid".to_owned(),
        ));
    }
    Ok(())
}

fn redacted_tool_name(tool_name: &str) -> String {
    let safe_identifier = !tool_name.is_empty()
        && tool_name.len() <= 128
        && tool_name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'));
    if safe_identifier {
        tool_name.to_owned()
    } else {
        format!("tool-{}", &sha256_hex(tool_name.as_bytes())[..10])
    }
}

fn audit_export_bounded(value: &impl Serialize) -> AiResult<String> {
    let output =
        serde_json::to_string_pretty(value).map_err(|error| AiError::Export(error.to_string()))?;
    if output.len() > MAX_AUDIT_EXPORT_BYTES {
        return Err(AiError::InvalidCustomTool(format!(
            "audit export exceeds {MAX_AUDIT_EXPORT_BYTES} bytes"
        )));
    }
    Ok(output)
}

fn audit_export_bounded_text(value: &str) -> AiResult<String> {
    if value.len() > MAX_AUDIT_EXPORT_BYTES {
        return Err(AiError::InvalidCustomTool(format!(
            "audit export exceeds {MAX_AUDIT_EXPORT_BYTES} bytes"
        )));
    }
    Ok(value.to_owned())
}

fn csv_field(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn markdown_field(value: &str) -> String {
    value
        .replace('|', "\\|")
        .replace(['\r', '\n'], " ")
        .replace('`', "'")
}

fn risk_key(risk: ToolRisk) -> &'static str {
    match risk {
        ToolRisk::Low => "low",
        ToolRisk::Medium => "medium",
        ToolRisk::High => "high",
    }
}

fn action_key(action: ToolAuditAction) -> &'static str {
    match action {
        ToolAuditAction::AutoApproved => "auto_approved",
        ToolAuditAction::Approved => "approved",
        ToolAuditAction::Denied => "denied",
        ToolAuditAction::Executed => "executed",
        ToolAuditAction::ExecutionFailed => "execution_failed",
        ToolAuditAction::FeedbackRound => "feedback_round",
    }
}

fn scope_key(scope: crate::tools::ToolApprovalScope) -> &'static str {
    match scope {
        crate::tools::ToolApprovalScope::Once => "once",
        crate::tools::ToolApprovalScope::Session => "session",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParameterKind {
    String,
    Number,
    Integer,
    Boolean,
}

#[derive(Debug, Clone)]
struct ParameterSpec {
    kind: ParameterKind,
    enum_values: Vec<Value>,
    minimum: Option<f64>,
    maximum: Option<f64>,
    max_length: Option<usize>,
}

#[derive(Debug, Clone)]
struct ParsedSchema {
    parameters: BTreeMap<String, ParameterSpec>,
    required: BTreeSet<String>,
}

fn validate_parameter_schema(schema: &Value) -> AiResult<ParsedSchema> {
    let bytes = serde_json::to_vec(schema)
        .map_err(|error| AiError::InvalidCustomTool(error.to_string()))?;
    if bytes.len() > MAX_CUSTOM_TOOL_SCHEMA_BYTES {
        return Err(AiError::InvalidCustomTool(format!(
            "parameter schema exceeds {MAX_CUSTOM_TOOL_SCHEMA_BYTES} bytes"
        )));
    }
    let object = schema.as_object().ok_or_else(|| {
        AiError::InvalidCustomTool("parameter schema must be a JSON object".to_owned())
    })?;
    reject_unknown_keys(
        object,
        &["type", "properties", "required", "additionalProperties"],
        "schema",
    )?;
    if object.get("type").and_then(Value::as_str) != Some("object") {
        return Err(AiError::InvalidCustomTool(
            "parameter schema root type must be 'object'".to_owned(),
        ));
    }
    if let Some(additional) = object.get("additionalProperties")
        && additional != &Value::Bool(false)
    {
        return Err(AiError::InvalidCustomTool(
            "parameter schema additionalProperties must be false".to_owned(),
        ));
    }
    let properties = object
        .get("properties")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            AiError::InvalidCustomTool(
                "parameter schema must contain a 'properties' object".to_owned(),
            )
        })?;
    if properties.len() > MAX_CUSTOM_TOOL_PARAMETERS {
        return Err(AiError::InvalidCustomTool(format!(
            "parameter schema contains more than {MAX_CUSTOM_TOOL_PARAMETERS} parameters"
        )));
    }
    let required = object
        .get("required")
        .map(parse_required_parameters)
        .transpose()?
        .unwrap_or_default();
    for name in &required {
        if !properties.contains_key(name) {
            return Err(AiError::InvalidCustomTool(format!(
                "required parameter '{name}' is not declared in properties"
            )));
        }
    }
    let mut parameters = BTreeMap::new();
    for (name, parameter_schema) in properties {
        if !is_valid_parameter_name(name) {
            return Err(AiError::InvalidCustomTool(format!(
                "parameter name '{name}' must match [A-Za-z_][A-Za-z0-9_-]{{0,63}}"
            )));
        }
        let spec = parse_parameter_schema(name, parameter_schema)?;
        parameters.insert(name.clone(), spec);
    }
    Ok(ParsedSchema {
        parameters,
        required,
    })
}

fn parse_required_parameters(value: &Value) -> AiResult<BTreeSet<String>> {
    let array = value.as_array().ok_or_else(|| {
        AiError::InvalidCustomTool("parameter schema 'required' must be an array".to_owned())
    })?;
    if array.len() > MAX_CUSTOM_TOOL_PARAMETERS {
        return Err(AiError::InvalidCustomTool(
            "parameter schema has too many required parameters".to_owned(),
        ));
    }
    let mut required = BTreeSet::new();
    for item in array {
        let name = item.as_str().ok_or_else(|| {
            AiError::InvalidCustomTool(
                "parameter schema required entries must be strings".to_owned(),
            )
        })?;
        if !required.insert(name.to_owned()) {
            return Err(AiError::InvalidCustomTool(format!(
                "duplicate required parameter '{name}'"
            )));
        }
    }
    Ok(required)
}

fn parse_parameter_schema(name: &str, schema: &Value) -> AiResult<ParameterSpec> {
    let object = schema.as_object().ok_or_else(|| {
        AiError::InvalidCustomTool(format!("schema for parameter '{name}' must be an object"))
    })?;
    reject_unknown_keys(
        object,
        &[
            "type",
            "description",
            "enum",
            "minimum",
            "maximum",
            "maxLength",
        ],
        &format!("parameter '{name}'"),
    )?;
    let kind = match object.get("type").and_then(Value::as_str) {
        Some("string") => ParameterKind::String,
        Some("number") => ParameterKind::Number,
        Some("integer") => ParameterKind::Integer,
        Some("boolean") => ParameterKind::Boolean,
        Some(other) => {
            return Err(AiError::InvalidCustomTool(format!(
                "parameter '{name}' has unsupported type '{other}'"
            )));
        }
        None => {
            return Err(AiError::InvalidCustomTool(format!(
                "parameter '{name}' is missing type"
            )));
        }
    };
    if let Some(description) = object.get("description") {
        let description = description.as_str().ok_or_else(|| {
            AiError::InvalidCustomTool(format!(
                "description for parameter '{name}' must be a string"
            ))
        })?;
        if description.chars().count() > 500
            || description
                .chars()
                .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
        {
            return Err(AiError::InvalidCustomTool(format!(
                "description for parameter '{name}' exceeds 500 characters or contains control characters"
            )));
        }
    }
    let minimum = parse_bound(object, "minimum", &kind, name)?;
    let maximum = parse_bound(object, "maximum", &kind, name)?;
    if minimum.zip(maximum).is_some_and(|(min, max)| min > max) {
        return Err(AiError::InvalidCustomTool(format!(
            "parameter '{name}' minimum must not exceed maximum"
        )));
    }
    let max_length = match object.get("maxLength") {
        Some(value) => {
            if kind != ParameterKind::String {
                return Err(AiError::InvalidCustomTool(format!(
                    "maxLength is only supported for string parameter '{name}'"
                )));
            }
            let max_length = value.as_u64().ok_or_else(|| {
                AiError::InvalidCustomTool(format!(
                    "maxLength for parameter '{name}' must be a positive integer"
                ))
            })?;
            if !(1..=MAX_ARGUMENT_STRING_CHARS as u64).contains(&max_length) {
                return Err(AiError::InvalidCustomTool(format!(
                    "maxLength for parameter '{name}' must be between 1 and {MAX_ARGUMENT_STRING_CHARS}"
                )));
            }
            Some(max_length as usize)
        }
        None => None,
    };
    if object.contains_key("minimum")
        && !matches!(kind, ParameterKind::Number | ParameterKind::Integer)
    {
        return Err(AiError::InvalidCustomTool(format!(
            "minimum is not supported for parameter '{name}'"
        )));
    }
    if object.contains_key("maximum")
        && !matches!(kind, ParameterKind::Number | ParameterKind::Integer)
    {
        return Err(AiError::InvalidCustomTool(format!(
            "maximum is not supported for parameter '{name}'"
        )));
    }
    let enum_values = match object.get("enum") {
        Some(value) => parse_enum_values(name, &kind, value, max_length)?,
        None => Vec::new(),
    };
    if let Some(minimum) = minimum {
        for value in &enum_values {
            if value.as_f64().is_some_and(|number| number < minimum) {
                return Err(AiError::InvalidCustomTool(format!(
                    "enum value for parameter '{name}' is below minimum"
                )));
            }
        }
    }
    if let Some(maximum) = maximum {
        for value in &enum_values {
            if value.as_f64().is_some_and(|number| number > maximum) {
                return Err(AiError::InvalidCustomTool(format!(
                    "enum value for parameter '{name}' exceeds maximum"
                )));
            }
        }
    }
    Ok(ParameterSpec {
        kind,
        enum_values,
        minimum,
        maximum,
        max_length,
    })
}

fn parse_bound(
    object: &Map<String, Value>,
    field: &str,
    kind: &ParameterKind,
    name: &str,
) -> AiResult<Option<f64>> {
    let Some(value) = object.get(field) else {
        return Ok(None);
    };
    if !matches!(kind, ParameterKind::Number | ParameterKind::Integer) {
        return Ok(None);
    }
    let number = value.as_f64().ok_or_else(|| {
        AiError::InvalidCustomTool(format!(
            "{field} for parameter '{name}' must be a finite number"
        ))
    })?;
    if !number.is_finite() {
        return Err(AiError::InvalidCustomTool(format!(
            "{field} for parameter '{name}' must be finite"
        )));
    }
    if *kind == ParameterKind::Integer && number.fract() != 0.0 {
        return Err(AiError::InvalidCustomTool(format!(
            "{field} for integer parameter '{name}' must be an integer"
        )));
    }
    Ok(Some(number))
}

fn parse_enum_values(
    name: &str,
    kind: &ParameterKind,
    value: &Value,
    max_length: Option<usize>,
) -> AiResult<Vec<Value>> {
    let array = value.as_array().ok_or_else(|| {
        AiError::InvalidCustomTool(format!("enum for parameter '{name}' must be an array"))
    })?;
    if array.is_empty() || array.len() > 64 {
        return Err(AiError::InvalidCustomTool(format!(
            "enum for parameter '{name}' must contain 1 to 64 values"
        )));
    }
    let mut seen = BTreeSet::new();
    let mut values = Vec::with_capacity(array.len());
    for item in array {
        validate_primitive_value(name, kind, item, max_length)?;
        let normalized = serde_json::to_string(item)
            .map_err(|error| AiError::InvalidCustomTool(error.to_string()))?;
        if !seen.insert(normalized) {
            return Err(AiError::InvalidCustomTool(format!(
                "enum for parameter '{name}' contains duplicate values"
            )));
        }
        values.push(item.clone());
    }
    Ok(values)
}

fn validate_primitive_value(
    name: &str,
    kind: &ParameterKind,
    value: &Value,
    max_length: Option<usize>,
) -> AiResult<()> {
    let valid = match kind {
        ParameterKind::String => value.as_str().is_some_and(|text| {
            text.chars().count() <= max_length.unwrap_or(MAX_ARGUMENT_STRING_CHARS)
                && !text
                    .chars()
                    .any(|character| character.is_control() && !matches!(character, '\t'))
        }),
        ParameterKind::Number => value
            .as_f64()
            .is_some_and(|number| number.is_finite() && value.is_number()),
        ParameterKind::Integer => {
            value.is_number()
                && value
                    .as_f64()
                    .is_some_and(|number| number.is_finite() && number.fract() == 0.0)
        }
        ParameterKind::Boolean => value.is_boolean(),
    };
    if !valid {
        return Err(AiError::InvalidCustomTool(format!(
            "value for parameter '{name}' does not match the declared type"
        )));
    }
    Ok(())
}

fn validate_argument_object(schema: &ParsedSchema, arguments: &Value) -> AiResult<()> {
    let object = arguments.as_object().ok_or_else(|| {
        AiError::InvalidCustomTool("tool arguments must be a JSON object".to_owned())
    })?;
    for key in object.keys() {
        if !schema.parameters.contains_key(key) {
            return Err(AiError::InvalidCustomTool(format!(
                "unknown parameter '{key}'"
            )));
        }
    }
    for required in &schema.required {
        if !object.contains_key(required) {
            return Err(AiError::InvalidCustomTool(format!(
                "missing required parameter '{required}'"
            )));
        }
    }
    for (name, value) in object {
        let spec = schema
            .parameters
            .get(name)
            .ok_or_else(|| AiError::InvalidCustomTool(format!("unknown parameter '{name}'")))?;
        validate_primitive_value(name, &spec.kind, value, spec.max_length)?;
        if spec.kind == ParameterKind::String
            && value
                .as_str()
                .is_some_and(|text| text.chars().count() > MAX_ARGUMENT_STRING_CHARS)
        {
            return Err(AiError::InvalidCustomTool(format!(
                "parameter '{name}' exceeds {MAX_ARGUMENT_STRING_CHARS} characters"
            )));
        }
        if let Some(minimum) = spec.minimum
            && value.as_f64().is_some_and(|number| number < minimum)
        {
            return Err(AiError::InvalidCustomTool(format!(
                "parameter '{name}' is below minimum {minimum}"
            )));
        }
        if let Some(maximum) = spec.maximum
            && value.as_f64().is_some_and(|number| number > maximum)
        {
            return Err(AiError::InvalidCustomTool(format!(
                "parameter '{name}' exceeds maximum {maximum}"
            )));
        }
        if !spec.enum_values.is_empty()
            && !spec
                .enum_values
                .iter()
                .any(|allowed| values_equal(allowed, value))
        {
            return Err(AiError::InvalidCustomTool(format!(
                "parameter '{name}' is not one of the allowed enum values"
            )));
        }
    }
    Ok(())
}

fn values_equal(left: &Value, right: &Value) -> bool {
    if left.is_number() && right.is_number() {
        left.as_f64() == right.as_f64()
    } else {
        left == right
    }
}

fn validate_command_template(template: &str, schema: &ParsedSchema) -> AiResult<()> {
    let parts = parse_command_template(template)?;
    let mut placeholders = BTreeSet::new();
    for part in &parts {
        if let TemplatePart::Placeholder(name) = part {
            if !schema.parameters.contains_key(name) {
                return Err(AiError::InvalidCustomTool(format!(
                    "template references unknown parameter '{name}'"
                )));
            }
            placeholders.insert(name.clone());
        }
    }
    for required in &schema.required {
        if !placeholders.contains(required) {
            return Err(AiError::InvalidCustomTool(format!(
                "required parameter '{required}' is missing from the command template"
            )));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TemplatePart {
    Literal(String),
    Placeholder(String),
}

fn parse_command_template(template: &str) -> AiResult<Vec<TemplatePart>> {
    if template.is_empty()
        || template != template.trim()
        || template.chars().count() > MAX_CUSTOM_TOOL_TEMPLATE_CHARS
    {
        return Err(AiError::InvalidCustomTool(format!(
            "command template must contain 1 to {MAX_CUSTOM_TOOL_TEMPLATE_CHARS} characters without surrounding whitespace"
        )));
    }
    if template
        .chars()
        .any(|character| character.is_control() || matches!(character, '\u{0000}'))
    {
        return Err(AiError::InvalidCustomTool(
            "command template must be a single line without control characters".to_owned(),
        ));
    }
    let mut parts = Vec::new();
    let mut literal = String::new();
    let mut chars = template.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(character) = chars.next() {
        let next = chars.peek().copied();
        if character == '{' && next == Some('{') {
            chars.next();
            if quote.is_some() {
                return Err(AiError::InvalidCustomTool(
                    "placeholders inside quoted strings are not allowed".to_owned(),
                ));
            }
            if !literal.is_empty() {
                parts.push(TemplatePart::Literal(std::mem::take(&mut literal)));
            }
            let mut name = String::new();
            let mut closed = false;
            for next_character in chars.by_ref() {
                if next_character == '}' {
                    if chars.peek().copied() == Some('}') {
                        chars.next();
                        closed = true;
                        break;
                    }
                    return Err(AiError::InvalidCustomTool(
                        "malformed placeholder in command template".to_owned(),
                    ));
                }
                if next_character == '{' {
                    return Err(AiError::InvalidCustomTool(
                        "nested placeholder in command template".to_owned(),
                    ));
                }
                name.push(next_character);
            }
            if !closed || !is_valid_parameter_name(&name) {
                return Err(AiError::InvalidCustomTool(format!(
                    "invalid placeholder '{{{{{name}}}}}' in command template"
                )));
            }
            parts.push(TemplatePart::Placeholder(name));
            continue;
        }
        if character == '}' && next == Some('}') {
            return Err(AiError::InvalidCustomTool(
                "stray closing braces in command template".to_owned(),
            ));
        }
        if matches!(character, '{' | '}') {
            return Err(AiError::InvalidCustomTool(
                "single braces are not allowed in command templates".to_owned(),
            ));
        }
        if matches!(
            character,
            ';' | '|' | '&' | '`' | '$' | '>' | '<' | '(' | ')' | '\\'
        ) {
            return Err(AiError::InvalidCustomTool(format!(
                "command template contains forbidden shell metacharacter '{character}'"
            )));
        }
        match quote {
            Some(active) if character == active => quote = None,
            Some('"') if character == '\'' => {}
            None if matches!(character, '\'' | '"') => quote = Some(character),
            _ => {}
        }
        literal.push(character);
    }
    if quote.is_some() {
        return Err(AiError::InvalidCustomTool(
            "command template contains an unterminated quote".to_owned(),
        ));
    }
    if !literal.is_empty() {
        parts.push(TemplatePart::Literal(literal));
    }
    let first = parts
        .first()
        .ok_or_else(|| AiError::InvalidCustomTool("command template is empty".to_owned()))?;
    let TemplatePart::Literal(first_literal) = first else {
        return Err(AiError::InvalidCustomTool(
            "command template must start with a fixed executable name".to_owned(),
        ));
    };
    let executable = first_literal.split_whitespace().next().unwrap_or_default();
    if executable.is_empty() || executable.starts_with('-') || executable.contains(['\'', '"', '='])
    {
        return Err(AiError::InvalidCustomTool(
            "command template must start with a fixed executable name".to_owned(),
        ));
    }
    Ok(parts)
}

fn render_argument(value: &Value) -> AiResult<String> {
    match value {
        Value::String(text) => Ok(posix_shell_escape(text)),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(value) => Ok(if *value { "true" } else { "false" }.to_owned()),
        _ => Err(AiError::InvalidCustomTool(
            "only string, number, integer, and boolean arguments can be rendered".to_owned(),
        )),
    }
}

fn inferred_minimum_risk(template: &str) -> ToolRisk {
    let executable = executable_name(template)
        .map(|name| name.to_ascii_lowercase())
        .unwrap_or_default();
    let executable = executable.rsplit('/').next().unwrap_or(&executable);
    if matches!(
        executable,
        "rm" | "rmdir"
            | "dd"
            | "mkfs"
            | "mount"
            | "umount"
            | "swapoff"
            | "shutdown"
            | "reboot"
            | "poweroff"
            | "halt"
            | "kill"
            | "pkill"
            | "killall"
            | "chmod"
            | "chown"
            | "chgrp"
            | "useradd"
            | "userdel"
            | "passwd"
            | "sudo"
            | "su"
            | "doas"
            | "systemctl"
            | "service"
            | "docker"
            | "podman"
            | "kubectl"
            | "iptables"
            | "nft"
            | "ufw"
            | "firewall-cmd"
            | "truncate"
            | "shred"
            | "mv"
            | "cp"
            | "tee"
    ) {
        ToolRisk::High
    } else {
        ToolRisk::Medium
    }
}

fn executable_name(template: &str) -> Option<&str> {
    let first = template.split_whitespace().next()?;
    if first.starts_with("{{") {
        None
    } else {
        Some(first)
    }
}

fn risk_rank(risk: ToolRisk) -> u8 {
    match risk {
        ToolRisk::Low => 0,
        ToolRisk::Medium => 1,
        ToolRisk::High => 2,
    }
}

fn reject_unknown_keys(
    object: &Map<String, Value>,
    allowed: &[&str],
    context: &str,
) -> AiResult<()> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(AiError::InvalidCustomTool(format!(
            "unsupported key '{key}' in {context}"
        )));
    }
    Ok(())
}

fn validate_identifier(label: &str, value: &str, max_chars: usize) -> AiResult<()> {
    let mut bytes = value.bytes();
    let first = bytes.next();
    if value.is_empty()
        || value.chars().count() > max_chars
        || !first.is_some_and(|byte| byte.is_ascii_alphanumeric())
        || !bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    {
        return Err(AiError::InvalidCustomTool(format!(
            "{label} must contain 1 to {max_chars} ASCII letters, digits, '_', '-', or '.'"
        )));
    }
    Ok(())
}

fn is_valid_parameter_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    name.len() <= 64
        && (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::ToolApprovalScope;

    fn schema(properties: Value, required: &[&str]) -> Value {
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        })
    }

    fn basic_tool(template: &str) -> CustomToolTemplate {
        CustomToolTemplate::new(
            "service_status",
            "服务状态",
            "查询指定服务状态",
            schema(
                json!({
                    "service": {"type": "string", "maxLength": 64},
                    "lines": {"type": "integer", "minimum": 1, "maximum": 200}
                }),
                &["service"],
            ),
            template,
        )
        .expect("template")
    }

    fn audit_event(
        sequence: u64,
        call_id: &str,
        tool_name: &str,
        action: ToolAuditAction,
    ) -> ToolAuditEvent {
        ToolAuditEvent {
            sequence,
            timestamp_ms: 1_700_000_000_000 + sequence as i64,
            call_id: Some(call_id.to_owned()),
            tool_name: Some(tool_name.to_owned()),
            risk: Some(ToolRisk::High),
            action,
            scope: Some(ToolApprovalScope::Once),
        }
    }

    #[test]
    fn new_template_defaults_to_medium_or_high_and_requires_approval() {
        let medium = basic_tool("systemctl status {{service}}");
        assert_eq!(medium.risk, ToolRisk::High);
        assert!(medium.force_approval);
        assert!(medium.requires_approval());
        let safe = CustomToolTemplate::new(
            "grep_log",
            "日志检索",
            "在日志中搜索关键词",
            schema(json!({"pattern": {"type": "string"}}), &["pattern"]),
            "grep -n {{pattern}} /var/log/app.log",
        )
        .expect("safe template");
        assert_eq!(safe.risk, ToolRisk::Medium);
        assert!(safe.force_approval);
        assert!(safe.requires_approval());
    }

    #[test]
    fn registry_blocks_builtin_name_collisions_and_exposes_model_policy() {
        assert!(
            CustomToolTemplate::new(
                "get_current_host",
                "冲突工具",
                "不应覆盖内置工具",
                schema(json!({}), &[]),
                "printf ok",
            )
            .is_err()
        );

        let registry =
            CustomToolRegistry::from_tools(vec![basic_tool("systemctl status {{service}}")])
                .expect("registry");
        let definitions = registry.to_openai_definitions().expect("definitions");
        assert_eq!(definitions.len(), 1);
        assert_eq!(definitions[0].name, "service_status");
        let policies = registry.policy_overrides();
        assert_eq!(
            policies.get("service_status"),
            Some(&ToolPolicyOverride::new(ToolRisk::High, true))
        );
    }

    #[test]
    fn dangerous_commands_cannot_be_downgraded_or_skip_approval() {
        let mut tool = basic_tool("rm -f {{service}}");
        assert_eq!(tool.risk, ToolRisk::High);
        tool.risk = ToolRisk::Medium;
        assert!(tool.validate().is_err());
        tool.risk = ToolRisk::High;
        tool.force_approval = false;
        assert!(tool.validate().is_err());
    }

    #[test]
    fn low_risk_custom_tools_are_rejected() {
        let mut tool = basic_tool("grep {{service}} /tmp/log");
        tool.risk = ToolRisk::Low;
        assert!(tool.validate().is_err());
        assert!(tool.with_risk(ToolRisk::Low).is_err());
    }

    #[test]
    fn validates_schema_subset_types_required_enum_bounds_and_max_length() {
        let parameters = schema(
            json!({
                "mode": {"type": "string", "enum": ["fast", "safe"], "maxLength": 8},
                "ratio": {"type": "number", "minimum": 0.1, "maximum": 0.9},
                "count": {"type": "integer", "minimum": 1, "maximum": 5},
                "force": {"type": "boolean"}
            }),
            &["mode"],
        );
        CustomToolTemplate::new(
            "mixed",
            "混合参数",
            "验证所有基础类型",
            parameters,
            "tool --mode={{mode}} --ratio={{ratio}} --count={{count}} --force={{force}}",
        )
        .expect("mixed tool");
        let unsupported = json!({
            "type": "object",
            "properties": {"tags": {"type": "array"}},
            "additionalProperties": false
        });
        assert!(CustomToolTemplate::new("bad", "Bad", "bad", unsupported, "tool").is_err());
        let extra_key = json!({
            "type": "object",
            "properties": {"x": {"type": "string", "pattern": ".*"}},
            "additionalProperties": false
        });
        assert!(CustomToolTemplate::new("bad", "Bad", "bad", extra_key, "tool {{x}}").is_err());
    }

    #[test]
    fn rejects_invalid_schema_bounds_required_and_names() {
        let bad_bounds = schema(
            json!({"count": {"type": "integer", "minimum": 5, "maximum": 2}}),
            &["count"],
        );
        assert!(
            CustomToolTemplate::new("bad", "Bad", "bad", bad_bounds, "tool {{count}}").is_err()
        );
        let missing_required = schema(json!({"x": {"type": "string"}}), &["x"]);
        assert!(CustomToolTemplate::new("bad", "Bad", "bad", missing_required, "tool").is_err());
        let bad_name = schema(json!({"bad name": {"type": "string"}}), &[]);
        assert!(CustomToolTemplate::new("bad", "Bad", "bad", bad_name, "tool").is_err());
        let bad_type = schema(json!({"x": {"type": "string", "minimum": 1}}), &[]);
        assert!(CustomToolTemplate::new("bad", "Bad", "bad", bad_type, "tool").is_err());
    }

    #[test]
    fn validates_arguments_and_rejects_missing_unknown_and_wrong_types() {
        let tool = basic_tool("systemctl status {{service}}");
        assert!(
            tool.render_command(&json!({"service": "nginx", "extra": "no"}))
                .is_err()
        );
        assert!(tool.render_command(&json!({})).is_err());
        assert!(tool.render_command(&json!({"service": 7})).is_err());
        assert!(
            tool.render_command(&json!({"service": "nginx", "lines": 0}))
                .is_err()
        );
        assert!(
            tool.render_command(&json!({"service": "nginx", "lines": 201}))
                .is_err()
        );
        assert!(
            tool.render_command(&json!({"service": "nginx", "lines": 1.5}))
                .is_err()
        );
    }

    #[test]
    fn validates_enum_and_string_max_length() {
        let parameters = schema(
            json!({"mode": {"type": "string", "enum": ["status", "restart"], "maxLength": 7}}),
            &["mode"],
        );
        let tool = CustomToolTemplate::new(
            "service_mode",
            "服务模式",
            "按枚举动作查询",
            parameters,
            "service {{mode}} nginx",
        )
        .expect("tool");
        assert_eq!(
            tool.render_command(&json!({"mode": "status"}))
                .expect("render"),
            "service 'status' nginx"
        );
        assert!(tool.render_command(&json!({"mode": "stop"})).is_err());
        assert!(
            tool.render_command(&json!({"mode": "x".repeat(8)}))
                .is_err()
        );
    }

    #[test]
    fn posix_escape_treats_injection_payload_as_one_literal_argument() {
        let escaped = posix_shell_escape("'; rm -rf / #");
        assert_eq!(escaped, "''\\''; rm -rf / #'");
        let tool = CustomToolTemplate::new(
            "echo_value",
            "回显值",
            "安全回显输入",
            schema(json!({"value": {"type": "string"}}), &["value"]),
            "printf %s {{value}}",
        )
        .expect("tool");
        let command = tool
            .render_command(&json!({"value": "'; rm -rf /"}))
            .expect("render");
        assert_eq!(command, "printf %s ''\\''; rm -rf /'");
        assert!(!command.contains("printf %s ''; rm"));
    }

    #[test]
    fn rendering_does_not_reparse_placeholder_text_in_values() {
        let parameters = schema(
            json!({"first": {"type": "string"}, "second": {"type": "string"}}),
            &["first", "second"],
        );
        let tool = CustomToolTemplate::new(
            "echo_two",
            "双参数",
            "回显两个参数",
            parameters,
            "printf %s {{first}} {{second}}",
        )
        .expect("tool");
        let command = tool
            .render_command(&json!({"first": "{{second}}", "second": "actual"}))
            .expect("render");
        assert_eq!(command, "printf %s '{{second}}' 'actual'");
    }

    #[test]
    fn rejects_unknown_missing_and_malformed_placeholders() {
        let parameters = schema(json!({"value": {"type": "string"}}), &["value"]);
        for template in [
            "echo {{unknown}}",
            "echo {{value}} {{",
            "echo {{ value }}",
            "echo {{value}} }}",
            "{{value}} arg",
        ] {
            assert!(
                CustomToolTemplate::new("bad", "Bad", "bad", parameters.clone(), template).is_err(),
                "template should fail: {template}"
            );
        }
        assert!(
            CustomToolTemplate::new(
                "missing_required",
                "Missing",
                "bad",
                parameters,
                "echo fixed"
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_quoted_placeholders_and_shell_metacharacters() {
        let parameters = schema(json!({"value": {"type": "string"}}), &["value"]);
        for template in [
            "echo \"{{value}}\"",
            "echo '{{value}}'",
            "echo {{value}}; id",
            "echo {{value}} | sh",
            "echo $(id) {{value}}",
            "echo `id` {{value}}",
            "echo {{value}} > /tmp/out",
            "echo {{value}} && id",
            "echo \\{{value}}",
        ] {
            assert!(
                CustomToolTemplate::new("bad", "Bad", "bad", parameters.clone(), template).is_err(),
                "template should fail: {template}"
            );
        }
    }

    #[test]
    fn windows_shell_is_explicitly_unsupported() {
        let tool = basic_tool("grep {{service}} /var/log/app.log");
        let error = tool
            .render_command_for_shell(&json!({"service": "nginx"}), CustomToolShell::Windows)
            .expect_err("Windows shell must be rejected");
        assert!(error.to_string().contains("POSIX"));
    }

    #[test]
    fn renders_numbers_booleans_and_defaults() {
        let parameters = schema(
            json!({
                "ratio": {"type": "number", "minimum": 0.0, "maximum": 2.0},
                "count": {"type": "integer", "minimum": 0, "maximum": 10},
                "force": {"type": "boolean"}
            }),
            &["ratio", "count", "force"],
        );
        let tool = CustomToolTemplate::new(
            "numeric",
            "数值参数",
            "测试数字和布尔值",
            parameters,
            "metric --ratio={{ratio}} --count={{count}} --force={{force}}",
        )
        .expect("tool")
        .with_output_limit(2_048)
        .expect("output")
        .with_timeout_secs(15)
        .expect("timeout");
        assert_eq!(
            tool.render_command(&json!({"ratio": 0.25, "count": 3, "force": true}))
                .expect("render"),
            "metric --ratio=0.25 --count=3 --force=true"
        );
        assert_eq!(tool.output_limit_chars, 2_048);
        assert_eq!(tool.timeout_secs, 15);
    }

    #[test]
    fn registry_roundtrip_upsert_remove_and_duplicate_case_folding() {
        let first = basic_tool("grep {{service}} /tmp/one.log");
        let second = CustomToolTemplate::new(
            "disk_usage",
            "磁盘检查",
            "查看指定挂载点",
            schema(json!({"path": {"type": "string"}}), &["path"]),
            "df -h {{path}}",
        )
        .expect("second");
        let mut registry = CustomToolRegistry::from_tools(vec![first.clone()]).expect("registry");
        registry.upsert(second.clone()).expect("upsert");
        assert_eq!(registry.len(), 2);
        let json = registry.to_json().expect("json");
        let decoded = CustomToolRegistry::from_json(&json).expect("decode");
        assert_eq!(decoded, registry);
        let duplicate = CustomToolTemplate::new(
            "DISK_USAGE",
            "重复",
            "重复 ID",
            schema(json!({"path": {"type": "string"}}), &["path"]),
            "df {{path}}",
        )
        .expect("duplicate template");
        assert!(CustomToolRegistry::from_tools(vec![second.clone(), duplicate]).is_err());
        assert!(registry.remove("disk_usage"));
        assert!(!registry.remove("disk_usage"));
        assert!(registry.get("service_status").is_some());
        registry.clear();
        assert!(registry.is_empty());
    }

    #[test]
    fn template_import_export_is_versioned_and_strict() {
        let template = basic_tool("grep {{service}} /var/log/app.log");
        let json = template.to_json().expect("export");
        let imported = CustomToolTemplate::from_json(&json).expect("import");
        assert_eq!(imported, template);
        assert!(CustomToolTemplate::from_json(r#"{"version":2,"tool":{}}"#).is_err());
        assert!(CustomToolTemplate::from_json(r#"{"version":1,"tool":{},"extra":1}"#).is_err());
        let mut value: Value = serde_json::from_str(&json).expect("value");
        value["tool"]
            .as_object_mut()
            .expect("tool")
            .remove("force_approval");
        assert!(CustomToolTemplate::from_json(&value.to_string()).is_err());
    }

    #[test]
    fn registry_rejects_oversized_wrong_version_and_invalid_members() {
        let oversized = "x".repeat(MAX_CUSTOM_TOOL_JSON_BYTES + 1);
        assert!(CustomToolRegistry::from_json(&oversized).is_err());
        assert!(CustomToolRegistry::from_json(r#"{"version":9,"tools":[]}"#).is_err());
        let invalid = json!({
            "version": 1,
            "tools": [{
                "id": "bad",
                "name": "Bad",
                "description": "Bad tool",
                "parameters": {"type": "object", "properties": {}},
                "command_template": "rm {{x}}",
                "output_limit_chars": 1000,
                "timeout_secs": 5,
                "risk": "medium",
                "force_approval": false
            }]
        });
        assert!(CustomToolRegistry::from_json(&invalid.to_string()).is_err());
    }

    #[test]
    fn audit_exports_redact_raw_call_ids_and_sensitive_names() {
        let events = vec![
            audit_event(
                1,
                "api_key=sk-top-secret-value",
                "rotate_token",
                ToolAuditAction::Approved,
            ),
            audit_event(2, "call-plain", "password=hunter2", ToolAuditAction::Denied),
        ];
        let json = export_tool_audit_json(&events).expect("json");
        let csv = export_tool_audit_csv(&events).expect("csv");
        let markdown = export_tool_audit_markdown(&events).expect("markdown");
        for output in [&json, &csv, &markdown] {
            assert!(!output.contains("sk-top-secret-value"));
            assert!(!output.contains("hunter2"));
            assert!(!output.contains("api_key="));
            assert!(!output.contains("password="));
            assert!(output.contains("approved"));
            assert!(output.contains("denied"));
        }
        assert!(json.contains("call-"));
        assert!(csv.starts_with("sequence,timestamp_ms,tool_name,risk,action,scope,call_ref\n"));
        assert!(markdown.starts_with("# AI 工具审计"));
        assert!(json.contains("rotate_token"));
        assert!(json.contains("tool-"));
    }

    #[test]
    fn audit_log_enforces_order_capacity_and_roundtrip() {
        let events = vec![
            audit_event(1, "one", "read_context", ToolAuditAction::Approved),
            audit_event(2, "two", "read_context", ToolAuditAction::FeedbackRound),
        ];
        let mut log = ToolAuditLog::from_events(events).expect("log");
        assert_eq!(log.len(), 2);
        let json = log.to_json().expect("json");
        assert_eq!(ToolAuditLog::from_json(&json).expect("decode"), log);
        for index in 3..=(MAX_TOOL_AUDIT_EVENTS + 10) {
            log.append(audit_event(
                index as u64,
                &format!("call-{index}"),
                "read_context",
                ToolAuditAction::Approved,
            ))
            .expect("append");
        }
        assert_eq!(log.len(), MAX_TOOL_AUDIT_EVENTS);
        assert!(
            log.events()
                .windows(2)
                .all(|pair| { pair[0].sequence < pair[1].sequence })
        );
        assert!(
            ToolAuditLog::from_events(vec![
                audit_event(2, "b", "tool", ToolAuditAction::Approved),
                audit_event(1, "a", "tool", ToolAuditAction::Denied),
            ])
            .is_err()
        );
        assert!(ToolAuditLog::from_json(r#"{"version":5,"events":[]}"#).is_err());
    }

    #[test]
    fn openai_definition_contains_approval_notice_and_schema() {
        let tool = basic_tool("grep {{service}} /var/log/app.log");
        let definition = tool.to_openai_definition().expect("definition");
        assert_eq!(definition.name, "service_status");
        assert!(definition.description.contains("批准"));
        assert_eq!(definition.parameters, tool.parameters);
    }
}

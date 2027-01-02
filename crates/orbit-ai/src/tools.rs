use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};

use crate::error::{AiError, AiResult};
use crate::session::ChatMessage;

pub const MAX_TOOL_ROUNDS: u8 = 4;
pub const MAX_TOOL_RESULT_CHARS: usize = 1_000_000;
const MAX_TOOL_ARGUMENT_BYTES: usize = 256 * 1024;
const MAX_TOOL_CALLS_PER_TURN: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolRisk {
    Low,
    Medium,
    High,
}

impl ToolRisk {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Low => "低风险",
            Self::Medium => "中风险",
            Self::High => "高风险",
        }
    }
}

pub fn risk_for_tool_name(name: &str) -> ToolRisk {
    let name = name.to_ascii_lowercase();
    if [
        "delete", "remove", "write", "edit", "exec", "shell", "command", "upload", "patch", "move",
        "rename", "chmod", "signal",
    ]
    .iter()
    .any(|word| name.contains(word))
    {
        ToolRisk::High
    } else if ["read", "list", "get", "search", "status", "info", "observe"]
        .iter()
        .any(|word| name.contains(word))
    {
        ToolRisk::Low
    } else {
        ToolRisk::Medium
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

impl ToolCall {
    pub fn new(id: impl Into<String>, name: impl Into<String>, arguments: Value) -> AiResult<Self> {
        let call = Self {
            id: id.into(),
            name: name.into(),
            arguments,
        };
        call.validate()?;
        Ok(call)
    }

    pub fn validate(&self) -> AiResult<()> {
        let id = self.id.trim();
        if id.is_empty() || id.chars().count() > 128 || id.chars().any(char::is_control) {
            return Err(AiError::InvalidToolCall(
                "tool call id must contain 1 to 128 non-control characters".to_owned(),
            ));
        }
        let name = self.name.trim();
        if name.is_empty()
            || name.len() > 128
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        {
            return Err(AiError::InvalidToolCall(
                "tool name may contain only ASCII letters, digits, '_', '-', and '.'".to_owned(),
            ));
        }
        if !self.arguments.is_object() {
            return Err(AiError::InvalidToolCall(
                "tool arguments must be a JSON object".to_owned(),
            ));
        }
        let bytes = serde_json::to_vec(&self.arguments)
            .map_err(|error| AiError::InvalidToolCall(error.to_string()))?;
        if bytes.len() > MAX_TOOL_ARGUMENT_BYTES {
            return Err(AiError::InvalidToolCall(format!(
                "tool arguments exceed {MAX_TOOL_ARGUMENT_BYTES} bytes"
            )));
        }
        Ok(())
    }

    pub(crate) fn to_openai_value(&self) -> AiResult<Value> {
        self.validate()?;
        Ok(json!({
            "id": self.id,
            "type": "function",
            "function": {
                "name": self.name,
                "arguments": serde_json::to_string(&self.arguments)
                    .map_err(|error| AiError::InvalidToolCall(error.to_string()))?,
            },
        }))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

impl ToolDefinition {
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: Value,
    ) -> AiResult<Self> {
        let definition = Self {
            name: name.into(),
            description: description.into(),
            parameters,
        };
        definition.validate()?;
        Ok(definition)
    }

    pub fn validate(&self) -> AiResult<()> {
        let call = ToolCall::new("schema", self.name.clone(), self.parameters.clone())?;
        call.validate()?;
        if self.description.chars().count() > 4096 {
            return Err(AiError::InvalidToolCall(
                "tool description exceeds 4096 characters".to_owned(),
            ));
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct ToolDefinitionRef<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    function: ToolFunctionRef<'a>,
}

#[derive(Serialize)]
struct ToolFunctionRef<'a> {
    name: &'a str,
    description: &'a str,
    parameters: &'a Value,
}

impl Serialize for ToolDefinition {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        ToolDefinitionRef {
            kind: "function",
            function: ToolFunctionRef {
                name: &self.name,
                description: &self.description,
                parameters: &self.parameters,
            },
        }
        .serialize(serializer)
    }
}

#[derive(Deserialize)]
struct ToolDefinitionWire {
    #[serde(rename = "type")]
    kind: String,
    function: ToolFunctionWire,
}

#[derive(Deserialize)]
struct ToolFunctionWire {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default = "empty_parameters")]
    parameters: Value,
}

fn empty_parameters() -> Value {
    json!({"type": "object", "properties": {}})
}

impl<'de> Deserialize<'de> for ToolDefinition {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = ToolDefinitionWire::deserialize(deserializer)?;
        if wire.kind != "function" {
            return Err(serde::de::Error::custom("tool type must be 'function'"));
        }
        Self::new(
            wire.function.name,
            wire.function.description,
            wire.function.parameters,
        )
        .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolApprovalPolicy {
    pub auto_approve_low_risk: bool,
    pub max_rounds: u8,
}

impl Default for ToolApprovalPolicy {
    fn default() -> Self {
        Self {
            auto_approve_low_risk: false,
            max_rounds: MAX_TOOL_ROUNDS,
        }
    }
}

impl ToolApprovalPolicy {
    pub fn new(auto_approve_low_risk: bool, max_rounds: u8) -> AiResult<Self> {
        let policy = Self {
            auto_approve_low_risk,
            max_rounds,
        };
        policy.validate()?;
        Ok(policy)
    }

    pub fn validate(&self) -> AiResult<()> {
        if !(1..=MAX_TOOL_ROUNDS).contains(&self.max_rounds) {
            return Err(AiError::InvalidToolPolicy(format!(
                "max_rounds must be between 1 and {MAX_TOOL_ROUNDS}"
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolApprovalRequest {
    pub call: ToolCall,
    pub risk: ToolRisk,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolPolicyOverride {
    pub risk: ToolRisk,
    pub force_approval: bool,
}

impl ToolPolicyOverride {
    pub const fn new(risk: ToolRisk, force_approval: bool) -> Self {
        Self {
            risk,
            force_approval,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolApprovalScope {
    Once,
    Session,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolApprovalOutcome {
    pub call: ToolCall,
    pub risk: ToolRisk,
    pub approved: bool,
    pub auto_approved: bool,
    pub scope: Option<ToolApprovalScope>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolTurnSubmission {
    pub pending: Vec<ToolApprovalRequest>,
    pub auto_approved: Vec<ToolApprovalOutcome>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    pub call_id: String,
    pub content: String,
}

impl ToolResult {
    pub fn new(call_id: impl Into<String>, content: impl Into<String>) -> AiResult<Self> {
        let result = Self {
            call_id: call_id.into(),
            content: content.into(),
        };
        result.validate()?;
        Ok(result)
    }

    pub fn validate(&self) -> AiResult<()> {
        if self.call_id.trim().is_empty() || self.call_id.chars().count() > 128 {
            return Err(AiError::InvalidToolCall(
                "tool result requires a valid call_id".to_owned(),
            ));
        }
        if self.content.chars().count() > MAX_TOOL_RESULT_CHARS {
            return Err(AiError::InvalidToolCall(format!(
                "tool result exceeds {MAX_TOOL_RESULT_CHARS} characters"
            )));
        }
        Ok(())
    }

    pub fn to_message(&self) -> AiResult<ChatMessage> {
        self.validate()?;
        Ok(ChatMessage::tool(
            self.call_id.clone(),
            self.content.clone(),
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolAuditAction {
    AutoApproved,
    Approved,
    Denied,
    Executed,
    ExecutionFailed,
    FeedbackRound,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolAuditEvent {
    pub sequence: u64,
    pub timestamp_ms: i64,
    pub call_id: Option<String>,
    pub tool_name: Option<String>,
    pub risk: Option<ToolRisk>,
    pub action: ToolAuditAction,
    pub scope: Option<ToolApprovalScope>,
}

#[derive(Debug, Clone)]
pub struct ToolLoop {
    policy: ToolApprovalPolicy,
    rounds_used: u8,
    pending: BTreeMap<String, ToolApprovalRequest>,
    session_auto_approved: BTreeSet<String>,
    pending_force_approval: BTreeSet<String>,
    audit: Vec<ToolAuditEvent>,
}

impl ToolLoop {
    pub fn new(policy: ToolApprovalPolicy) -> AiResult<Self> {
        policy.validate()?;
        Ok(Self {
            policy,
            rounds_used: 0,
            pending: BTreeMap::new(),
            session_auto_approved: BTreeSet::new(),
            pending_force_approval: BTreeSet::new(),
            audit: Vec::new(),
        })
    }

    pub fn policy(&self) -> &ToolApprovalPolicy {
        &self.policy
    }

    pub fn rounds_used(&self) -> u8 {
        self.rounds_used
    }

    pub fn rounds_remaining(&self) -> u8 {
        self.policy.max_rounds.saturating_sub(self.rounds_used)
    }

    pub fn can_continue(&self) -> bool {
        self.rounds_used < self.policy.max_rounds
    }

    pub fn pending(&self) -> Vec<&ToolApprovalRequest> {
        self.pending.values().collect()
    }

    pub fn audit(&self) -> &[ToolAuditEvent] {
        &self.audit
    }

    pub fn audit_json(&self) -> AiResult<String> {
        serde_json::to_string_pretty(&self.audit)
            .map_err(|error| AiError::Export(error.to_string()))
    }

    pub fn submit_tool_calls(&mut self, calls: Vec<ToolCall>) -> AiResult<ToolTurnSubmission> {
        self.submit_tool_calls_inner(calls, &BTreeMap::new())
    }

    pub fn submit_tool_calls_with_policies(
        &mut self,
        calls: Vec<ToolCall>,
        policies: &BTreeMap<String, ToolPolicyOverride>,
    ) -> AiResult<ToolTurnSubmission> {
        self.submit_tool_calls_inner(calls, policies)
    }

    fn submit_tool_calls_inner(
        &mut self,
        calls: Vec<ToolCall>,
        policies: &BTreeMap<String, ToolPolicyOverride>,
    ) -> AiResult<ToolTurnSubmission> {
        if calls.is_empty() {
            return Ok(ToolTurnSubmission {
                pending: Vec::new(),
                auto_approved: Vec::new(),
            });
        }
        if !self.can_continue() {
            return Err(AiError::TooManyToolRounds {
                max: self.policy.max_rounds,
            });
        }
        if calls.len() > MAX_TOOL_CALLS_PER_TURN {
            return Err(AiError::InvalidToolCall(format!(
                "a model turn may request at most {MAX_TOOL_CALLS_PER_TURN} tool calls"
            )));
        }
        if !self.pending.is_empty() {
            return Err(AiError::InvalidToolPolicy(
                "resolve pending tool approvals before submitting another model turn".to_owned(),
            ));
        }
        for call in &calls {
            call.validate()?;
        }
        let mut ids = BTreeSet::new();
        for call in &calls {
            if !ids.insert(call.id.as_str()) {
                return Err(AiError::InvalidToolCall(format!(
                    "duplicate tool call id '{}'",
                    call.id
                )));
            }
        }

        let mut pending = Vec::new();
        let mut auto_approved = Vec::new();
        for call in calls {
            let policy = policies.get(&call.name).copied();
            let risk = policy
                .map(|policy| policy.risk)
                .unwrap_or_else(|| risk_for_tool_name(&call.name));
            let force_approval = policy.is_some_and(|policy| policy.force_approval);
            let session_auto = self.session_auto_approved.contains(&call.name);
            let auto = !force_approval
                && ((risk == ToolRisk::Low && self.policy.auto_approve_low_risk)
                    || (risk != ToolRisk::High && session_auto));
            if auto {
                let outcome = ToolApprovalOutcome {
                    call: call.clone(),
                    risk,
                    approved: true,
                    auto_approved: true,
                    scope: Some(if session_auto {
                        ToolApprovalScope::Session
                    } else {
                        ToolApprovalScope::Once
                    }),
                };
                self.record_audit(
                    Some(&call),
                    Some(risk),
                    ToolAuditAction::AutoApproved,
                    outcome.scope,
                );
                auto_approved.push(outcome);
            } else {
                let request = ToolApprovalRequest {
                    reason: if force_approval {
                        "this custom tool can execute commands on the selected remote host and requires explicit approval every time".to_owned()
                    } else {
                        approval_reason(risk)
                    },
                    call: call.clone(),
                    risk,
                };
                if force_approval {
                    self.pending_force_approval.insert(call.id.clone());
                }
                self.pending.insert(call.id.clone(), request.clone());
                pending.push(request);
            }
        }
        Ok(ToolTurnSubmission {
            pending,
            auto_approved,
        })
    }

    pub fn approve(
        &mut self,
        call_id: &str,
        scope: ToolApprovalScope,
    ) -> AiResult<ToolApprovalOutcome> {
        let request = self
            .pending
            .remove(call_id)
            .ok_or_else(|| AiError::ApprovalNotFound(call_id.to_owned()))?;
        let force_approval = self.pending_force_approval.remove(call_id);
        if scope == ToolApprovalScope::Session && request.risk != ToolRisk::High && !force_approval
        {
            self.session_auto_approved.insert(request.call.name.clone());
        }
        self.record_audit(
            Some(&request.call),
            Some(request.risk),
            ToolAuditAction::Approved,
            Some(scope),
        );
        Ok(ToolApprovalOutcome {
            call: request.call,
            risk: request.risk,
            approved: true,
            auto_approved: false,
            scope: Some(scope),
        })
    }

    pub fn deny(&mut self, call_id: &str) -> AiResult<ToolApprovalOutcome> {
        let request = self
            .pending
            .remove(call_id)
            .ok_or_else(|| AiError::ApprovalNotFound(call_id.to_owned()))?;
        self.pending_force_approval.remove(call_id);
        self.record_audit(
            Some(&request.call),
            Some(request.risk),
            ToolAuditAction::Denied,
            None,
        );
        Ok(ToolApprovalOutcome {
            call: request.call,
            risk: request.risk,
            approved: false,
            auto_approved: false,
            scope: None,
        })
    }

    pub fn record_execution(&mut self, call: &ToolCall, risk: ToolRisk, succeeded: bool) {
        self.record_audit(
            Some(call),
            Some(risk),
            if succeeded {
                ToolAuditAction::Executed
            } else {
                ToolAuditAction::ExecutionFailed
            },
            None,
        );
    }

    /// Converts tool results into tool-role messages and consumes one feedback
    /// round. At most `MAX_TOOL_ROUNDS` rounds are accepted.
    pub fn feedback_round(&mut self, results: Vec<ToolResult>) -> AiResult<(u8, Vec<ChatMessage>)> {
        if !self.pending.is_empty() {
            return Err(AiError::InvalidToolPolicy(
                "approve or deny every pending tool call before sending results".to_owned(),
            ));
        }
        if results.len() > MAX_TOOL_CALLS_PER_TURN {
            return Err(AiError::InvalidToolCall(format!(
                "a feedback round may contain at most {MAX_TOOL_CALLS_PER_TURN} results"
            )));
        }
        if self.rounds_used >= self.policy.max_rounds {
            return Err(AiError::TooManyToolRounds {
                max: self.policy.max_rounds,
            });
        }
        let mut messages = Vec::with_capacity(results.len());
        for result in results {
            messages.push(result.to_message()?);
        }
        self.rounds_used += 1;
        self.record_audit(None, None, ToolAuditAction::FeedbackRound, None);
        Ok((self.rounds_used, messages))
    }

    fn record_audit(
        &mut self,
        call: Option<&ToolCall>,
        risk: Option<ToolRisk>,
        action: ToolAuditAction,
        scope: Option<ToolApprovalScope>,
    ) {
        self.audit.push(ToolAuditEvent {
            sequence: self.audit.len() as u64 + 1,
            timestamp_ms: now_ms(),
            call_id: call.map(|call| call.id.clone()),
            tool_name: call.map(|call| call.name.clone()),
            risk,
            action,
            scope,
        });
    }
}

fn approval_reason(risk: ToolRisk) -> String {
    match risk {
        ToolRisk::Low => "read-only or low-impact tool; approval is required by policy".to_owned(),
        ToolRisk::Medium => "this tool can change workspace state and requires approval".to_owned(),
        ToolRisk::High => {
            "this tool can modify or execute on a remote target and requires approval".to_owned()
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, name: &str, arguments: Value) -> ToolCall {
        ToolCall::new(id, name, arguments).expect("tool call")
    }

    #[test]
    fn approvals_auto_approve_low_risk_and_keep_high_risk_manual() {
        let policy = ToolApprovalPolicy::new(true, MAX_TOOL_ROUNDS).expect("valid policy");
        let mut loop_state = ToolLoop::new(policy).expect("loop");
        let submission = loop_state
            .submit_tool_calls(vec![
                call("read-1", "read_file", json!({"path": "/etc/hosts"})),
                call("delete-1", "delete_file", json!({"path": "/tmp/a"})),
            ])
            .expect("submit");
        assert_eq!(submission.auto_approved.len(), 1);
        assert_eq!(submission.auto_approved[0].call.id, "read-1");
        assert_eq!(submission.pending.len(), 1);
        assert_eq!(submission.pending[0].risk, ToolRisk::High);

        let approved = loop_state
            .approve("delete-1", ToolApprovalScope::Once)
            .expect("approve");
        assert!(approved.approved);
        assert!(loop_state.pending().is_empty());
        assert!(loop_state.audit().iter().any(|event| {
            event.action == ToolAuditAction::AutoApproved
                && event.tool_name.as_deref() == Some("read_file")
        }));
        assert!(loop_state.audit().iter().all(|event| {
            !serde_json::to_string(event)
                .expect("audit JSON")
                .contains("/etc/hosts")
        }));
    }

    #[test]
    fn session_approval_auto_approves_same_medium_tool_but_not_high_risk() {
        let mut loop_state = ToolLoop::new(ToolApprovalPolicy::default()).expect("loop");
        let first = loop_state
            .submit_tool_calls(vec![call("one", "inspect_host", json!({}))])
            .expect("submit");
        assert_eq!(first.pending.len(), 1);
        loop_state
            .approve("one", ToolApprovalScope::Session)
            .expect("approve");
        let second = loop_state
            .submit_tool_calls(vec![
                call("two", "inspect_host", json!({})),
                call("three", "delete_host", json!({})),
            ])
            .expect("submit");
        assert_eq!(second.auto_approved.len(), 1);
        assert_eq!(second.auto_approved[0].call.id, "two");
        assert_eq!(second.pending[0].call.id, "three");
    }

    #[test]
    fn forced_policy_overrides_risk_and_never_auto_approves_a_session() {
        let policy = ToolApprovalPolicy::new(true, MAX_TOOL_ROUNDS).expect("valid policy");
        let mut loop_state = ToolLoop::new(policy).expect("loop");
        let policies = BTreeMap::from([(
            "read_logs".to_owned(),
            ToolPolicyOverride::new(ToolRisk::Medium, true),
        )]);
        let first = loop_state
            .submit_tool_calls_with_policies(
                vec![call("one", "read_logs", json!({"pattern": "ERROR"}))],
                &policies,
            )
            .expect("submit");
        assert!(first.auto_approved.is_empty());
        assert_eq!(first.pending.len(), 1);
        assert_eq!(first.pending[0].risk, ToolRisk::Medium);
        assert!(first.pending[0].reason.contains("explicit approval"));

        loop_state
            .approve("one", ToolApprovalScope::Session)
            .expect("approve");
        let second = loop_state
            .submit_tool_calls_with_policies(
                vec![call("two", "read_logs", json!({"pattern": "WARN"}))],
                &policies,
            )
            .expect("submit");
        assert!(second.auto_approved.is_empty());
        assert_eq!(second.pending.len(), 1);
    }

    #[test]
    fn execution_results_are_audited_without_arguments() {
        let mut loop_state = ToolLoop::new(ToolApprovalPolicy::default()).expect("loop");
        let tool_call = call("exec-1", "grep_logs", json!({"pattern": "secret-token"}));
        loop_state.record_execution(&tool_call, ToolRisk::Medium, true);
        loop_state.record_execution(&tool_call, ToolRisk::Medium, false);
        assert_eq!(loop_state.audit().len(), 2);
        assert_eq!(loop_state.audit()[0].action, ToolAuditAction::Executed);
        assert_eq!(
            loop_state.audit()[1].action,
            ToolAuditAction::ExecutionFailed
        );
        assert!(
            !loop_state
                .audit_json()
                .expect("audit json")
                .contains("secret-token")
        );
    }

    #[test]
    fn feedback_is_limited_to_four_rounds() {
        let mut loop_state = ToolLoop::new(ToolApprovalPolicy::default()).expect("loop");
        for round in 1..=MAX_TOOL_ROUNDS {
            let (actual, messages) = loop_state
                .feedback_round(vec![ToolResult::new("call", "ok").expect("result")])
                .expect("feedback");
            assert_eq!(actual, round);
            assert_eq!(messages.len(), 1);
        }
        let error = loop_state.feedback_round(Vec::new());
        assert!(matches!(
            error,
            Err(AiError::TooManyToolRounds {
                max: MAX_TOOL_ROUNDS
            })
        ));
        assert!(!loop_state.can_continue());
    }

    #[test]
    fn tool_definitions_use_openai_function_shape() {
        let definition = ToolDefinition::new(
            "read_file",
            "Read a remote file",
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        )
        .expect("definition");
        let encoded = serde_json::to_value(&definition).expect("serialize");
        assert_eq!(encoded["type"], "function");
        assert_eq!(encoded["function"]["name"], "read_file");
        let decoded: ToolDefinition = serde_json::from_value(encoded).expect("deserialize");
        assert_eq!(decoded, definition);
        assert!(ToolCall::new("bad", "bad name", json!({})).is_err());
    }
}

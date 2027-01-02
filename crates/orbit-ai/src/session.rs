use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::{AiError, AiResult};
use crate::knowledge::KnowledgeCitation;
use crate::tools::ToolCall;

pub const CHAT_SESSION_VERSION: u32 = 1;
pub const DEFAULT_CONTEXT_BUDGET_CHARS: usize = 240_000;
const MAX_TITLE_CHARS: usize = 120;
const MAX_MODEL_CHARS: usize = 256;
const MAX_MESSAGE_CHARS: usize = 4_000_000;
const MAX_MESSAGES: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatRole {
    System,
    User,
    Assistant,
    Tool,
}

impl ChatRole {
    pub const fn as_openai(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "系统",
            Self::User => "用户",
            Self::Assistant => "助手",
            Self::Tool => "工具",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<KnowledgeCitation>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self::new(ChatRole::System, content)
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self::new(ChatRole::User, content)
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self::new(ChatRole::Assistant, content)
    }

    pub fn tool(call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::Tool,
            content: content.into(),
            name: None,
            tool_call_id: Some(call_id.into()),
            tool_calls: Vec::new(),
            sources: Vec::new(),
        }
    }

    pub fn new(role: ChatRole, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            name: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
            sources: Vec::new(),
        }
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn with_tool_calls(mut self, tool_calls: Vec<ToolCall>) -> Self {
        self.tool_calls = tool_calls;
        self
    }

    pub fn with_sources(mut self, sources: Vec<KnowledgeCitation>) -> Self {
        self.sources = sources;
        self
    }

    pub fn validate(&self) -> AiResult<()> {
        if self.content.chars().count() > MAX_MESSAGE_CHARS {
            return Err(AiError::InvalidSession(format!(
                "message content exceeds {MAX_MESSAGE_CHARS} characters"
            )));
        }
        if self
            .name
            .as_ref()
            .is_some_and(|name| name.chars().count() > 128)
        {
            return Err(AiError::InvalidSession(
                "message name exceeds 128 characters".to_owned(),
            ));
        }
        if self.role == ChatRole::Tool
            && self
                .tool_call_id
                .as_deref()
                .is_none_or(|id| id.trim().is_empty())
        {
            return Err(AiError::InvalidSession(
                "tool message requires a tool_call_id".to_owned(),
            ));
        }
        if self.tool_calls.len() > 32 {
            return Err(AiError::InvalidSession(
                "message contains more than 32 tool calls".to_owned(),
            ));
        }
        for call in &self.tool_calls {
            call.validate()?;
        }
        if self.sources.len() > 16 {
            return Err(AiError::InvalidSession(
                "message contains more than 16 knowledge citations".to_owned(),
            ));
        }
        for source in &self.sources {
            source.validate()?;
        }
        Ok(())
    }

    pub(crate) fn to_openai_value(&self) -> AiResult<Value> {
        self.validate()?;
        let mut object = json!({
            "role": self.role.as_openai(),
            "content": self.content,
        });
        let map = object
            .as_object_mut()
            .ok_or_else(|| AiError::InvalidSession("message is not an object".to_owned()))?;
        if self.role == ChatRole::Assistant && !self.tool_calls.is_empty() {
            map.insert(
                "tool_calls".to_owned(),
                Value::Array(
                    self.tool_calls
                        .iter()
                        .map(ToolCall::to_openai_value)
                        .collect::<AiResult<Vec<_>>>()?,
                ),
            );
        }
        if let Some(name) = &self.name {
            map.insert("name".to_owned(), json!(name));
        }
        if let Some(call_id) = &self.tool_call_id {
            map.insert("tool_call_id".to_owned(), json!(call_id));
        }
        Ok(object)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatSession {
    pub id: String,
    pub title: String,
    pub model: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub messages: Vec<ChatMessage>,
}

impl ChatSession {
    pub fn new(model: impl Into<String>) -> Self {
        let now = now_ms();
        Self {
            id: Uuid::new_v4().to_string(),
            title: "新会话".to_owned(),
            model: model.into(),
            created_at_ms: now,
            updated_at_ms: now,
            messages: Vec::new(),
        }
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into().trim().to_owned();
        self
    }

    pub fn validate(&self) -> AiResult<()> {
        if self.id.trim().is_empty() || self.id.chars().count() > 128 {
            return Err(AiError::InvalidSession(
                "session id must contain 1 to 128 characters".to_owned(),
            ));
        }
        if self.title.trim().is_empty() || self.title.chars().count() > MAX_TITLE_CHARS {
            return Err(AiError::InvalidSession(format!(
                "session title must contain 1 to {MAX_TITLE_CHARS} characters"
            )));
        }
        if self.model.trim().is_empty() || self.model.chars().count() > MAX_MODEL_CHARS {
            return Err(AiError::InvalidSession(
                "session model must contain 1 to 256 characters".to_owned(),
            ));
        }
        if self.messages.len() > MAX_MESSAGES {
            return Err(AiError::InvalidSession(format!(
                "session contains more than {MAX_MESSAGES} messages"
            )));
        }
        for message in &self.messages {
            message.validate()?;
        }
        Ok(())
    }

    pub fn push_message(&mut self, message: ChatMessage) -> AiResult<()> {
        message.validate()?;
        if self.messages.len() >= MAX_MESSAGES {
            return Err(AiError::InvalidSession(format!(
                "session contains more than {MAX_MESSAGES} messages"
            )));
        }
        if self.title == "新会话" && message.role == ChatRole::User {
            let title = message
                .content
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !title.is_empty() {
                self.title = title.chars().take(MAX_TITLE_CHARS).collect();
            }
        }
        self.messages.push(message);
        self.updated_at_ms = now_ms();
        Ok(())
    }

    pub fn rename(&mut self, title: impl Into<String>) -> AiResult<()> {
        let title = title.into().trim().to_owned();
        if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS {
            return Err(AiError::InvalidSession(format!(
                "session title must contain 1 to {MAX_TITLE_CHARS} characters"
            )));
        }
        self.title = title;
        self.updated_at_ms = now_ms();
        Ok(())
    }

    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        self.title.to_lowercase().contains(&query)
            || self.model.to_lowercase().contains(&query)
            || self
                .messages
                .iter()
                .any(|message| message.content.to_lowercase().contains(&query))
    }

    pub fn to_json(&self) -> AiResult<String> {
        self.validate()?;
        let document =
            serde_json::to_value(self).map_err(|error| AiError::Export(error.to_string()))?;
        let document = json!({
            "version": CHAT_SESSION_VERSION,
            "session": document,
        });
        serde_json::to_string_pretty(&document).map_err(|error| AiError::Export(error.to_string()))
    }

    pub fn from_json(json: &str) -> AiResult<Self> {
        let document: Value = serde_json::from_str(json)
            .map_err(|error| AiError::Export(format!("invalid session JSON: {error}")))?;
        let version = document
            .get("version")
            .and_then(Value::as_u64)
            .ok_or_else(|| AiError::Export("session export is missing version".to_owned()))?;
        if version != u64::from(CHAT_SESSION_VERSION) {
            return Err(AiError::Export(format!(
                "unsupported session export version {version}"
            )));
        }
        let session = document
            .get("session")
            .cloned()
            .ok_or_else(|| AiError::Export("session export is missing session".to_owned()))?;
        let session: Self = serde_json::from_value(session)
            .map_err(|error| AiError::Export(format!("invalid session payload: {error}")))?;
        session.validate()?;
        Ok(session)
    }

    pub fn to_markdown(&self) -> AiResult<String> {
        self.validate()?;
        let mut output = String::new();
        output.push_str("# ");
        output.push_str(&single_line(&self.title));
        output.push_str("\n\n");
        output.push_str(&format!("- Model: `{}`\n", self.model));
        output.push_str(&format!("- Session: `{}`\n", self.id));
        output.push_str(&format!("- Messages: {}\n\n", self.messages.len()));
        for message in &self.messages {
            output.push_str(&format!("## {}\n\n", message.role.label()));
            output.push_str(&message.content);
            output.push_str("\n\n");
        }
        Ok(output)
    }
}

fn single_line(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn search_sessions<'a>(sessions: &'a [ChatSession], query: &str) -> Vec<&'a ChatSession> {
    sessions
        .iter()
        .filter(|session| session.matches(query))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextBudget {
    pub max_chars: usize,
}

impl ContextBudget {
    pub const fn new(max_chars: usize) -> Self {
        Self { max_chars }
    }
}

impl Default for ContextBudget {
    fn default() -> Self {
        Self {
            max_chars: DEFAULT_CONTEXT_BUDGET_CHARS,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContextFit {
    pub messages: Vec<ChatMessage>,
    pub omitted_messages: usize,
    pub truncated: bool,
    pub estimated_tokens: usize,
}

/// Keeps system instructions first, then packs the newest conversation messages
/// into the character budget. A message that crosses the boundary is trimmed
/// from the front so the newest content is retained; older messages are dropped.
pub fn fit_context(messages: &[ChatMessage], budget: ContextBudget) -> ContextFit {
    let max_chars = budget.max_chars.max(1);
    let mut selected = Vec::new();
    let mut used = 0_usize;
    let mut truncated = false;
    let mut omitted_messages = 0_usize;
    let mut selected_indices = std::collections::BTreeSet::new();

    for (index, message) in messages.iter().enumerate() {
        if message.role != ChatRole::System {
            continue;
        }
        let chars = message.content.chars().count();
        if used.saturating_add(chars) <= max_chars {
            selected.push(message.clone());
            used += chars;
            selected_indices.insert(index);
        } else {
            let remaining = max_chars.saturating_sub(used);
            if remaining > 0 && !truncated {
                let mut trimmed = message.clone();
                trimmed.content = trimmed.content.chars().take(remaining).collect();
                selected.push(trimmed);
                used = max_chars;
                truncated = true;
            } else {
                omitted_messages += 1;
                if remaining > 0 {
                    truncated = true;
                }
            }
        }
    }

    let mut newest = Vec::new();
    for (index, message) in messages.iter().enumerate().rev() {
        if selected_indices.contains(&index) || message.role == ChatRole::System {
            continue;
        }
        let chars = message.content.chars().count();
        if used.saturating_add(chars) <= max_chars {
            newest.push(message.clone());
            used += chars;
        } else if newest.is_empty() {
            let remaining = max_chars.saturating_sub(used);
            if remaining > 0 {
                let mut trimmed = message.clone();
                let skip = chars.saturating_sub(remaining);
                trimmed.content = trimmed.content.chars().skip(skip).collect();
                newest.push(trimmed);
                used = max_chars;
                truncated = true;
            } else {
                omitted_messages += 1;
            }
        } else {
            omitted_messages += 1;
        }
    }
    newest.reverse();
    selected.extend(newest);
    ContextFit {
        messages: selected,
        omitted_messages,
        truncated,
        estimated_tokens: used.div_ceil(4),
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

    #[test]
    fn session_roundtrips_json_and_markdown_and_searches_messages() {
        let mut session = ChatSession::new("model-a");
        session
            .push_message(ChatMessage::user("检查 PostgreSQL 日志"))
            .expect("push");
        session
            .push_message(ChatMessage::assistant("我会先读取最近的日志。"))
            .expect("push");
        assert_eq!(session.title, "检查 PostgreSQL 日志");

        let json = session.to_json().expect("json");
        let decoded = ChatSession::from_json(&json).expect("decode");
        assert_eq!(decoded, session);
        let markdown = session.to_markdown().expect("markdown");
        assert!(markdown.contains("# 检查 PostgreSQL 日志"));
        assert!(markdown.contains("## 用户"));
        assert!(markdown.contains("PostgreSQL"));

        assert_eq!(search_sessions(&[session.clone()], "postgres").len(), 1);
        assert!(search_sessions(&[session], "redis").is_empty());
    }

    #[test]
    fn context_budget_keeps_system_and_newest_messages() {
        let messages = vec![
            ChatMessage::system("system instructions"),
            ChatMessage::user("old message"),
            ChatMessage::assistant("recent answer"),
            ChatMessage::user("newest question"),
        ];
        let fit = fit_context(&messages, ContextBudget::new(42));
        assert_eq!(fit.messages[0].role, ChatRole::System);
        assert_eq!(fit.messages[0].content, "system instructions");
        assert!(
            fit.messages
                .iter()
                .any(|message| message.content == "newest question")
        );
        let used = fit
            .messages
            .iter()
            .map(|message| message.content.chars().count())
            .sum::<usize>();
        assert!(used <= 42);
        assert!(fit.omitted_messages >= 1);
        assert_eq!(fit.estimated_tokens, used.div_ceil(4));
    }

    #[test]
    fn context_budget_trims_one_oversized_message() {
        let messages = vec![ChatMessage::user("abcdefghij")];
        let fit = fit_context(&messages, ContextBudget::new(4));
        assert_eq!(fit.messages.len(), 1);
        assert_eq!(fit.messages[0].content, "ghij");
        assert!(fit.truncated);
    }

    #[test]
    fn rejects_unknown_session_versions() {
        let error = ChatSession::from_json(r#"{"version":2,"session":{}}"#);
        assert!(matches!(error, Err(AiError::Export(_))));
    }
}

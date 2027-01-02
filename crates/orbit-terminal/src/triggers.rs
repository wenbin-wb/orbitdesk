//! Terminal output trigger rules, streaming matcher, and event engine.

use std::collections::{HashMap, HashSet, VecDeque};

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAX_TRIGGER_RULES: usize = 256;
pub const MAX_TRIGGER_RULE_ID_BYTES: usize = 128;
pub const MAX_TRIGGER_RULE_NAME_BYTES: usize = 256;
pub const MAX_TRIGGER_PATTERN_BYTES: usize = 4_096;
pub const MAX_TRIGGER_REGEX_SIZE: usize = 64 * 1024;
pub const MAX_TRIGGER_REGEX_NEST_LIMIT: u32 = 64;
pub const MAX_TRIGGER_ACTIONS: usize = 32;
pub const MAX_TRIGGER_TEMPLATE_BYTES: usize = 4_096;
pub const MAX_TRIGGER_EVENT_TEXT_BYTES: usize = 4_096;
pub const MAX_TRIGGER_MATCH_OUTPUT_BYTES: usize = 8 * 1024;
pub const MAX_TRIGGER_CAPTURE_GROUPS: usize = 32;
pub const MAX_TRIGGER_MATCHES_PER_LINE: usize = 32;
pub const MAX_TRIGGER_EVENTS_PER_BATCH: usize = 256;
pub const MAX_TRIGGER_PENDING_EVENTS: usize = 256;
pub const MAX_TRIGGER_SESSIONS: usize = 256;
pub const MAX_TRIGGER_SCOPE_PATTERNS: usize = 32;
pub const MAX_TRIGGER_SCOPE_PATTERN_BYTES: usize = 128;
pub const MAX_TRIGGER_DELAY_MS: u64 = 86_400_000;
const MAX_TRIGGER_COLOR_BYTES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OutputTriggerError {
    #[error("too many output trigger rules: limit is {max}")]
    TooManyRules { max: usize },
    #[error("duplicate output trigger rule id: {0}")]
    DuplicateRuleId(String),
    #[error("invalid output trigger rule at index {index}: {message}")]
    InvalidRule { index: usize, message: String },
    #[error("invalid output trigger regex at index {index}: {message}")]
    InvalidRegex { index: usize, message: String },
    #[error("invalid output trigger JSON: {0}")]
    InvalidJson(String),
    #[error("unsupported iTerm2 trigger action: {0}")]
    UnsupportedItermAction(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputTriggerScope {
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub groups: Vec<String>,
}

impl OutputTriggerScope {
    pub fn any() -> Self {
        Self::default()
    }

    pub fn matches(&self, host: Option<&str>, group: Option<&str>) -> bool {
        scope_matches(self, host, group)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum OutputTriggerRange {
    #[default]
    Match,
    Capture {
        group: usize,
    },
    Bytes {
        start: usize,
        end: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum OutputTriggerAction {
    Notify {
        #[serde(default)]
        title: String,
        body: String,
    },
    Bell,
    Highlight {
        #[serde(default)]
        range: OutputTriggerRange,
        color: String,
        #[serde(default)]
        label: Option<String>,
    },
    SetTitle {
        title: String,
    },
    SendText {
        text: String,
    },
    RunLocalCommand {
        command: String,
    },
}

fn default_enabled() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputTriggerRule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    pub pattern: String,
    #[serde(default)]
    pub case_insensitive: bool,
    #[serde(default)]
    pub actions: Vec<OutputTriggerAction>,
    #[serde(default)]
    pub scope: OutputTriggerScope,
    #[serde(default)]
    pub once: bool,
    #[serde(default)]
    pub delay_ms: u64,
    #[serde(default)]
    pub cooldown_ms: u64,
}

impl OutputTriggerRule {
    pub fn validate(&self) -> Result<(), OutputTriggerError> {
        validate_and_compile_rule(self, 0).map(|_| ())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputTriggerSpan {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputTriggerEvent {
    pub rule_id: String,
    pub session_id: String,
    pub action: OutputTriggerAction,
    pub line: String,
    pub matched_text: String,
    pub match_span: OutputTriggerSpan,
    pub capture_spans: Vec<Option<OutputTriggerSpan>>,
    pub highlight_span: Option<OutputTriggerSpan>,
    pub line_truncated: bool,
    pub matched_truncated: bool,
    pub triggered_at_ms: u64,
    pub due_at_ms: u64,
    pub delayed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputTriggerContext<'a> {
    pub session_id: &'a str,
    pub host: Option<&'a str>,
    pub group: Option<&'a str>,
    pub now_ms: u64,
}

impl<'a> OutputTriggerContext<'a> {
    pub const fn new(
        session_id: &'a str,
        host: Option<&'a str>,
        group: Option<&'a str>,
        now_ms: u64,
    ) -> Self {
        Self {
            session_id,
            host,
            group,
            now_ms,
        }
    }
}

#[derive(Default)]
struct SessionState {
    text_carry: String,
    text_truncated: bool,
    raw_carry: Vec<u8>,
    raw_truncated: bool,
    paused: bool,
    once_fired: HashSet<String>,
    last_fired_at: HashMap<String, u64>,
    last_seen_ms: u64,
}

impl SessionState {
    fn clear_carry(&mut self) {
        self.text_carry.clear();
        self.text_truncated = false;
        self.raw_carry.clear();
        self.raw_truncated = false;
    }
}

#[derive(Default)]
pub struct OutputTriggerEngine {
    rules: Vec<OutputTriggerRule>,
    regexes: Vec<Regex>,
    sessions: HashMap<String, SessionState>,
    pending: VecDeque<OutputTriggerEvent>,
    globally_paused: bool,
}

impl std::fmt::Debug for OutputTriggerEngine {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OutputTriggerEngine")
            .field("rules", &self.rules)
            .field("sessions", &self.sessions.len())
            .field("pending_events", &self.pending.len())
            .field("globally_paused", &self.globally_paused)
            .finish()
    }
}

impl OutputTriggerEngine {
    pub fn new(rules: Vec<OutputTriggerRule>) -> Result<Self, OutputTriggerError> {
        let mut engine = Self::default();
        engine.set_rules(rules)?;
        Ok(engine)
    }

    pub fn from_json(json: &str) -> Result<Self, OutputTriggerError> {
        Self::new(import_rules_json(json)?)
    }

    pub fn set_rules(&mut self, rules: Vec<OutputTriggerRule>) -> Result<(), OutputTriggerError> {
        let compiled = compile_rules(&rules)?;
        let active_ids = rules
            .iter()
            .map(|rule| rule.id.as_str())
            .collect::<HashSet<_>>();
        for state in self.sessions.values_mut() {
            state
                .once_fired
                .retain(|rule_id| active_ids.contains(rule_id.as_str()));
            state
                .last_fired_at
                .retain(|rule_id, _| active_ids.contains(rule_id.as_str()));
        }
        self.rules = rules;
        self.regexes = compiled;
        self.pending.clear();
        Ok(())
    }

    pub fn rules(&self) -> &[OutputTriggerRule] {
        &self.rules
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    pub fn pending_event_count(&self) -> usize {
        self.pending.len()
    }

    pub fn export_json(&self) -> Result<String, OutputTriggerError> {
        export_rules_json(&self.rules)
    }

    pub fn import_json(&mut self, json: &str) -> Result<usize, OutputTriggerError> {
        let rules = import_rules_json(json)?;
        let count = rules.len();
        self.set_rules(rules)?;
        Ok(count)
    }

    pub fn set_sensitive_prompt(&mut self, session_id: &str, active: bool) {
        if active {
            let state = self.session_state(session_id, 0);
            state.paused = true;
            state.clear_carry();
            self.pending.retain(|event| event.session_id != session_id);
        } else if let Some(state) = self.sessions.get_mut(session_id) {
            state.paused = false;
        }
    }

    pub fn is_sensitive_prompt(&self, session_id: &str) -> bool {
        self.sessions
            .get(session_id)
            .is_some_and(|state| state.paused)
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.globally_paused = paused;
        if paused {
            self.pending.clear();
            for state in self.sessions.values_mut() {
                state.clear_carry();
            }
        }
    }

    pub fn is_paused(&self) -> bool {
        self.globally_paused
    }

    pub fn close_session(&mut self, session_id: &str) {
        self.sessions.remove(session_id);
        self.pending.retain(|event| event.session_id != session_id);
    }

    pub fn close_all_sessions(&mut self) {
        self.sessions.clear();
        self.pending.clear();
    }

    pub fn shutdown(&mut self) {
        self.close_all_sessions();
        self.globally_paused = false;
    }

    pub fn clear_pending_events(&mut self) {
        self.pending.clear();
    }

    pub fn feed(
        &mut self,
        context: &OutputTriggerContext<'_>,
        chunk: &str,
    ) -> Vec<OutputTriggerEvent> {
        if self.globally_paused {
            return Vec::new();
        }
        self.session_state(context.session_id, context.now_ms);
        if self
            .sessions
            .get(context.session_id)
            .is_some_and(|state| state.paused)
        {
            if let Some(state) = self.sessions.get_mut(context.session_id) {
                state.clear_carry();
            }
            return Vec::new();
        }
        let mut events = Vec::new();
        let mut budget = MAX_TRIGGER_EVENTS_PER_BATCH;
        let mut start = 0usize;
        while start < chunk.len() && budget > 0 {
            let newline = chunk[start..].find('\n');
            let (segment_end, has_newline) = match newline {
                Some(offset) => (start + offset, true),
                None => (chunk.len(), false),
            };
            let complete_line = {
                let state = self
                    .sessions
                    .get_mut(context.session_id)
                    .expect("session inserted above");
                if !state.text_truncated
                    && append_bounded_str(
                        &mut state.text_carry,
                        &chunk[start..segment_end],
                        MAX_TRIGGER_MATCH_OUTPUT_BYTES,
                    )
                {
                    state.text_truncated = true;
                }
                if has_newline {
                    let mut line = std::mem::take(&mut state.text_carry);
                    let truncated = state.text_truncated;
                    state.text_truncated = false;
                    if line.ends_with('\r') {
                        line.pop();
                    }
                    Some((line, truncated))
                } else {
                    None
                }
            };
            start = if has_newline {
                segment_end + 1
            } else {
                chunk.len()
            };
            if let Some((line, truncated)) = complete_line {
                self.process_line_into(context, &line, truncated, &mut events, &mut budget);
            }
        }
        events
    }

    pub fn feed_bytes(
        &mut self,
        context: &OutputTriggerContext<'_>,
        chunk: &[u8],
    ) -> Vec<OutputTriggerEvent> {
        if self.globally_paused {
            return Vec::new();
        }
        self.session_state(context.session_id, context.now_ms);
        if self
            .sessions
            .get(context.session_id)
            .is_some_and(|state| state.paused)
        {
            if let Some(state) = self.sessions.get_mut(context.session_id) {
                state.clear_carry();
            }
            return Vec::new();
        }
        let mut events = Vec::new();
        let mut budget = MAX_TRIGGER_EVENTS_PER_BATCH;
        let mut start = 0usize;
        while start < chunk.len() && budget > 0 {
            let newline = chunk[start..].iter().position(|byte| *byte == b'\n');
            let (segment_end, has_newline) = match newline {
                Some(offset) => (start + offset, true),
                None => (chunk.len(), false),
            };
            let complete_line = {
                let state = self
                    .sessions
                    .get_mut(context.session_id)
                    .expect("session inserted above");
                if !state.raw_truncated
                    && append_bounded_bytes(
                        &mut state.raw_carry,
                        &chunk[start..segment_end],
                        MAX_TRIGGER_MATCH_OUTPUT_BYTES,
                    )
                {
                    state.raw_truncated = true;
                }
                if has_newline {
                    let raw = std::mem::take(&mut state.raw_carry);
                    let truncated = state.raw_truncated;
                    state.raw_truncated = false;
                    let raw = raw.strip_suffix(b"\r").unwrap_or(&raw);
                    Some((crate::integration::clean_terminal_output(raw), truncated))
                } else {
                    None
                }
            };
            start = if has_newline {
                segment_end + 1
            } else {
                chunk.len()
            };
            if let Some((line, truncated)) = complete_line {
                self.process_line_into(context, &line, truncated, &mut events, &mut budget);
            }
        }
        events
    }

    pub fn flush(&mut self, context: &OutputTriggerContext<'_>) -> Vec<OutputTriggerEvent> {
        if self.globally_paused {
            return Vec::new();
        }
        let Some(state) = self.sessions.get_mut(context.session_id) else {
            return Vec::new();
        };
        if state.paused {
            state.clear_carry();
            return Vec::new();
        }
        let text = std::mem::take(&mut state.text_carry);
        let text_truncated = state.text_truncated;
        state.text_truncated = false;
        let raw = std::mem::take(&mut state.raw_carry);
        let raw_truncated = state.raw_truncated;
        state.raw_truncated = false;
        let mut events = Vec::new();
        let mut budget = MAX_TRIGGER_EVENTS_PER_BATCH;
        if !text.is_empty() || text_truncated {
            let line = text.strip_suffix('\r').unwrap_or(&text);
            self.process_line_into(context, line, text_truncated, &mut events, &mut budget);
        }
        if budget > 0 && (!raw.is_empty() || raw_truncated) {
            let raw = raw.strip_suffix(b"\r").unwrap_or(&raw);
            let line = crate::integration::clean_terminal_output(raw);
            self.process_line_into(context, &line, raw_truncated, &mut events, &mut budget);
        }
        events
    }

    pub fn poll_due(&mut self, now_ms: u64) -> Vec<OutputTriggerEvent> {
        if self.globally_paused || self.pending.is_empty() {
            return Vec::new();
        }
        let mut events = Vec::new();
        let mut remaining = VecDeque::with_capacity(self.pending.len());
        while let Some(event) = self.pending.pop_front() {
            let session_paused = self
                .sessions
                .get(&event.session_id)
                .is_some_and(|state| state.paused);
            if !session_paused
                && event.due_at_ms <= now_ms
                && events.len() < MAX_TRIGGER_EVENTS_PER_BATCH
            {
                events.push(event);
            } else if !session_paused {
                remaining.push_back(event);
            }
        }
        self.pending = remaining;
        events
    }

    fn session_state(&mut self, session_id: &str, now_ms: u64) -> &mut SessionState {
        if !self.sessions.contains_key(session_id)
            && self.sessions.len() >= MAX_TRIGGER_SESSIONS
            && let Some(oldest) = self
                .sessions
                .iter()
                .min_by_key(|(_, state)| state.last_seen_ms)
                .map(|(id, _)| id.clone())
        {
            self.sessions.remove(&oldest);
            self.pending.retain(|event| event.session_id != oldest);
        }
        let state = self.sessions.entry(session_id.to_owned()).or_default();
        state.last_seen_ms = now_ms;
        state
    }

    fn process_line_into(
        &mut self,
        context: &OutputTriggerContext<'_>,
        line: &str,
        line_truncated: bool,
        events: &mut Vec<OutputTriggerEvent>,
        budget: &mut usize,
    ) {
        let rule_count = self.rules.len();
        for index in 0..rule_count {
            if *budget == 0 {
                break;
            }
            let rule = &self.rules[index];
            if !rule.enabled || !scope_matches(&rule.scope, context.host, context.group) {
                continue;
            }
            let regex = &self.regexes[index];
            let Some(state) = self.sessions.get(context.session_id) else {
                continue;
            };
            if rule.once && state.once_fired.contains(&rule.id) {
                continue;
            }
            if let Some(last) = state.last_fired_at.get(&rule.id)
                && !cooldown_elapsed(*last, context.now_ms, rule.cooldown_ms)
            {
                continue;
            }
            let mut match_count = 0usize;
            for captures in regex.captures_iter(line) {
                if *budget == 0 {
                    break;
                }
                let Some(full) = captures.get(0) else {
                    continue;
                };
                if full.start() == full.end() {
                    continue;
                }
                if match_count >= MAX_TRIGGER_MATCHES_PER_LINE {
                    break;
                }
                match_count += 1;
                if let Some(state) = self.sessions.get(context.session_id) {
                    if rule.once && state.once_fired.contains(&rule.id) {
                        break;
                    }
                    if let Some(last) = state.last_fired_at.get(&rule.id)
                        && !cooldown_elapsed(*last, context.now_ms, rule.cooldown_ms)
                    {
                        break;
                    }
                }
                let (matched_text, matched_truncated) =
                    truncate_text(full.as_str(), MAX_TRIGGER_EVENT_TEXT_BYTES);
                let match_span = OutputTriggerSpan {
                    start: full.start(),
                    end: full.end(),
                };
                let group_limit = captures
                    .len()
                    .min(MAX_TRIGGER_CAPTURE_GROUPS.saturating_add(1));
                let mut capture_values = Vec::with_capacity(group_limit);
                let mut capture_spans = Vec::with_capacity(group_limit);
                capture_values.push(Some(matched_text.clone()));
                capture_spans.push(Some(match_span));
                for group in 1..group_limit {
                    match captures.get(group) {
                        Some(span) => {
                            let (text, _) =
                                truncate_text(span.as_str(), MAX_TRIGGER_EVENT_TEXT_BYTES);
                            capture_values.push(Some(text));
                            capture_spans.push(Some(OutputTriggerSpan {
                                start: span.start(),
                                end: span.end(),
                            }));
                        }
                        None => {
                            capture_values.push(None);
                            capture_spans.push(None);
                        }
                    }
                }
                if let Some(state) = self.sessions.get_mut(context.session_id) {
                    if rule.once {
                        state.once_fired.insert(rule.id.clone());
                    }
                    state.last_fired_at.insert(rule.id.clone(), context.now_ms);
                }
                let due_at_ms = context.now_ms.saturating_add(rule.delay_ms);
                let delayed = rule.delay_ms > 0;
                for action in &rule.actions {
                    if *budget == 0 {
                        break;
                    }
                    let (resolved, highlight_span) =
                        resolve_action(action, &capture_values, &capture_spans, match_span, line);
                    let event = OutputTriggerEvent {
                        rule_id: rule.id.clone(),
                        session_id: context.session_id.to_owned(),
                        action: resolved,
                        line: line.to_owned(),
                        matched_text: matched_text.clone(),
                        match_span,
                        capture_spans: capture_spans.clone(),
                        highlight_span,
                        line_truncated,
                        matched_truncated,
                        triggered_at_ms: context.now_ms,
                        due_at_ms,
                        delayed,
                    };
                    if delayed {
                        if self.pending.len() >= MAX_TRIGGER_PENDING_EVENTS {
                            self.pending.pop_front();
                        }
                        self.pending.push_back(event);
                    } else {
                        events.push(event);
                    }
                    *budget -= 1;
                }
                if rule.once {
                    break;
                }
            }
        }
    }
}

pub fn validate_trigger_rules(rules: &[OutputTriggerRule]) -> Result<(), OutputTriggerError> {
    compile_rules(rules).map(|_| ())
}

pub fn expand_capture_template(template: &str, captures: &[Option<String>]) -> String {
    let mut output = String::new();
    let bytes = template.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let Some(character) = template[index..].chars().next() else {
            break;
        };
        match character {
            '\\' => {
                let next_index = index + 1;
                if let Some(next) = template
                    .get(next_index..)
                    .and_then(|rest| rest.chars().next())
                {
                    if let Some(digit) = next.to_digit(10) {
                        push_capture(&mut output, captures, digit as usize);
                        index = next_index + next.len_utf8();
                        continue;
                    }
                    if next == '\\' {
                        push_char_bounded(&mut output, '\\');
                        index = next_index + 1;
                        continue;
                    }
                }
                push_char_bounded(&mut output, '\\');
                index += 1;
            }
            '$' => {
                let next_index = index + 1;
                if let Some(next) = template
                    .get(next_index..)
                    .and_then(|rest| rest.chars().next())
                {
                    if next == '$' {
                        push_char_bounded(&mut output, '$');
                        index = next_index + 1;
                        continue;
                    }
                    if next == '{' {
                        if let Some(close) = template[next_index + 1..].find('}') {
                            let content = &template[next_index + 1..next_index + 1 + close];
                            if !content.is_empty()
                                && content.bytes().all(|byte| byte.is_ascii_digit())
                                && let Ok(group) = content.parse::<usize>()
                            {
                                push_capture(&mut output, captures, group);
                                index = next_index + 1 + close + 1;
                                continue;
                            }
                        }
                        push_char_bounded(&mut output, '$');
                        index += 1;
                        continue;
                    }
                    if next.is_ascii_digit() {
                        let mut end = next_index;
                        while end < bytes.len() && bytes[end].is_ascii_digit() {
                            end += 1;
                        }
                        if let Ok(group) = template[next_index..end].parse::<usize>() {
                            push_capture(&mut output, captures, group);
                        }
                        index = end;
                        continue;
                    }
                }
                push_char_bounded(&mut output, '$');
                index += 1;
            }
            other => {
                push_char_bounded(&mut output, other);
                index += other.len_utf8();
            }
        }
    }
    output
}

pub fn export_rules_json(rules: &[OutputTriggerRule]) -> Result<String, OutputTriggerError> {
    validate_trigger_rules(rules)?;
    let wrapper = serde_json::json!({
        "version": 1u32,
        "triggers": rules,
    });
    serde_json::to_string_pretty(&wrapper)
        .map_err(|error| OutputTriggerError::InvalidJson(error.to_string()))
}

pub fn import_rules_json(json: &str) -> Result<Vec<OutputTriggerRule>, OutputTriggerError> {
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|error| OutputTriggerError::InvalidJson(error.to_string()))?;
    let items = match value {
        serde_json::Value::Array(items) => items,
        serde_json::Value::Object(ref object) => {
            if let Some(triggers) = object.get("triggers").or_else(|| object.get("Triggers")) {
                triggers.as_array().cloned().ok_or_else(|| {
                    OutputTriggerError::InvalidJson("triggers must be an array".to_owned())
                })?
            } else if (object.contains_key("regex") && object.contains_key("action"))
                || object.contains_key("pattern")
            {
                vec![value.clone()]
            } else {
                return Err(OutputTriggerError::InvalidJson(
                    "expected a trigger array or an object with triggers".to_owned(),
                ));
            }
        }
        _ => {
            return Err(OutputTriggerError::InvalidJson(
                "expected a trigger array or object".to_owned(),
            ));
        }
    };
    let mut rules = Vec::with_capacity(items.len());
    for (index, item) in items.into_iter().enumerate() {
        let object = item.as_object().ok_or_else(|| {
            OutputTriggerError::InvalidJson(format!("trigger at index {index} must be an object"))
        })?;
        let rule = if object.contains_key("regex") && object.contains_key("action") {
            map_iterm2_trigger(&item, index)?
        } else {
            let mut rule: OutputTriggerRule = serde_json::from_value(item).map_err(|error| {
                OutputTriggerError::InvalidJson(format!(
                    "trigger at index {index} is invalid: {error}"
                ))
            })?;
            if rule.id.trim().is_empty() {
                rule.id = format!("trigger-{}", index + 1);
            }
            if rule.name.trim().is_empty() {
                rule.name = rule.id.clone();
            }
            rule
        };
        rules.push(rule);
    }
    validate_trigger_rules(&rules)?;
    Ok(rules)
}

fn map_iterm2_trigger(
    value: &serde_json::Value,
    index: usize,
) -> Result<OutputTriggerRule, OutputTriggerError> {
    let object = value.as_object().ok_or_else(|| {
        OutputTriggerError::InvalidJson(format!("trigger at index {index} must be an object"))
    })?;
    let pattern = object
        .get("regex")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            OutputTriggerError::InvalidJson("iTerm2 trigger regex must be a string".to_owned())
        })?
        .to_owned();
    let action_name = object
        .get("action")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            OutputTriggerError::InvalidJson("iTerm2 trigger action must be a string".to_owned())
        })?;
    let parameter = object
        .get("parameter")
        .map(|value| {
            value.as_str().map(str::to_owned).ok_or_else(|| {
                OutputTriggerError::InvalidJson(
                    "iTerm2 trigger parameter must be a string".to_owned(),
                )
            })
        })
        .transpose()?
        .unwrap_or_default();
    let id = object
        .get("id")
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("iterm2-trigger-{}", index + 1));
    let name = object
        .get("name")
        .and_then(serde_json::Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("iTerm2 Trigger {}", index + 1));
    let enabled = object
        .get("enabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let case_insensitive = object
        .get("caseInsensitive")
        .and_then(serde_json::Value::as_bool)
        .or_else(|| {
            object
                .get("caseSensitive")
                .and_then(serde_json::Value::as_bool)
                .map(|case_sensitive| !case_sensitive)
        })
        .unwrap_or(false);
    let once = object
        .get("once")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let delay_ms = object
        .get("delayMs")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let cooldown_ms = object
        .get("cooldownMs")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let scope = match object.get("scope") {
        Some(scope) => serde_json::from_value(scope.clone()).map_err(|error| {
            OutputTriggerError::InvalidJson(format!("invalid trigger scope: {error}"))
        })?,
        None => OutputTriggerScope::default(),
    };
    let normalized = action_name
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    let action = match normalized.as_str() {
        "notify" => OutputTriggerAction::Notify {
            title: name.clone(),
            body: parameter,
        },
        "bell" => OutputTriggerAction::Bell,
        "highlightline" | "highlightmatch" | "highlight" => OutputTriggerAction::Highlight {
            range: OutputTriggerRange::Match,
            color: "yellow".to_owned(),
            label: if parameter.is_empty() {
                None
            } else {
                Some(parameter)
            },
        },
        "settitle" => OutputTriggerAction::SetTitle { title: parameter },
        "sendtext" => OutputTriggerAction::SendText { text: parameter },
        "runcommand" | "runlocalcommand" => {
            OutputTriggerAction::RunLocalCommand { command: parameter }
        }
        _ => {
            return Err(OutputTriggerError::UnsupportedItermAction(
                action_name.to_owned(),
            ));
        }
    };
    Ok(OutputTriggerRule {
        id,
        name,
        enabled,
        pattern,
        case_insensitive,
        actions: vec![action],
        scope,
        once,
        delay_ms,
        cooldown_ms,
    })
}

fn compile_rules(rules: &[OutputTriggerRule]) -> Result<Vec<Regex>, OutputTriggerError> {
    if rules.len() > MAX_TRIGGER_RULES {
        return Err(OutputTriggerError::TooManyRules {
            max: MAX_TRIGGER_RULES,
        });
    }
    let mut ids = HashSet::with_capacity(rules.len());
    for rule in rules {
        if !ids.insert(rule.id.as_str()) {
            return Err(OutputTriggerError::DuplicateRuleId(rule.id.clone()));
        }
    }
    let mut compiled = Vec::with_capacity(rules.len());
    for (index, rule) in rules.iter().enumerate() {
        compiled.push(validate_and_compile_rule(rule, index)?);
    }
    Ok(compiled)
}

fn validate_and_compile_rule(
    rule: &OutputTriggerRule,
    index: usize,
) -> Result<Regex, OutputTriggerError> {
    validate_rule_fields(rule, index)?;
    let mut builder = RegexBuilder::new(&rule.pattern);
    builder
        .case_insensitive(rule.case_insensitive)
        .size_limit(MAX_TRIGGER_REGEX_SIZE)
        .dfa_size_limit(MAX_TRIGGER_REGEX_SIZE)
        .nest_limit(MAX_TRIGGER_REGEX_NEST_LIMIT);
    let regex = builder
        .build()
        .map_err(|error| OutputTriggerError::InvalidRegex {
            index,
            message: error.to_string(),
        })?;
    if regex.captures_len() > MAX_TRIGGER_CAPTURE_GROUPS.saturating_add(1) {
        return Err(invalid_rule(
            index,
            format!("regex has more than {MAX_TRIGGER_CAPTURE_GROUPS} capture groups"),
        ));
    }
    Ok(regex)
}

fn validate_rule_fields(rule: &OutputTriggerRule, index: usize) -> Result<(), OutputTriggerError> {
    if rule.id.trim().is_empty()
        || rule.id.len() > MAX_TRIGGER_RULE_ID_BYTES
        || rule.id.chars().any(char::is_control)
    {
        return Err(invalid_rule(
            index,
            format!("id must be 1-{MAX_TRIGGER_RULE_ID_BYTES} bytes without control characters"),
        ));
    }
    if rule.name.len() > MAX_TRIGGER_RULE_NAME_BYTES || rule.name.chars().any(char::is_control) {
        return Err(invalid_rule(
            index,
            format!(
                "name must be at most {MAX_TRIGGER_RULE_NAME_BYTES} bytes without control characters"
            ),
        ));
    }
    if rule.pattern.is_empty()
        || rule.pattern.len() > MAX_TRIGGER_PATTERN_BYTES
        || rule.pattern.contains('\0')
    {
        return Err(invalid_rule(
            index,
            format!("pattern must be 1-{MAX_TRIGGER_PATTERN_BYTES} bytes without NUL"),
        ));
    }
    if rule.delay_ms > MAX_TRIGGER_DELAY_MS || rule.cooldown_ms > MAX_TRIGGER_DELAY_MS {
        return Err(invalid_rule(
            index,
            format!("delay and cooldown must be at most {MAX_TRIGGER_DELAY_MS} ms"),
        ));
    }
    validate_scope(&rule.scope, index)?;
    if rule.actions.is_empty() || rule.actions.len() > MAX_TRIGGER_ACTIONS {
        return Err(invalid_rule(
            index,
            format!("actions must contain 1-{MAX_TRIGGER_ACTIONS} entries"),
        ));
    }
    for action in &rule.actions {
        validate_action(action, index)?;
    }
    Ok(())
}

fn validate_scope(scope: &OutputTriggerScope, index: usize) -> Result<(), OutputTriggerError> {
    if scope.hosts.len() > MAX_TRIGGER_SCOPE_PATTERNS
        || scope.groups.len() > MAX_TRIGGER_SCOPE_PATTERNS
    {
        return Err(invalid_rule(
            index,
            format!("scope supports at most {MAX_TRIGGER_SCOPE_PATTERNS} host/group patterns"),
        ));
    }
    for pattern in scope.hosts.iter().chain(scope.groups.iter()) {
        if pattern.trim().is_empty()
            || pattern.len() > MAX_TRIGGER_SCOPE_PATTERN_BYTES
            || pattern.chars().any(char::is_control)
        {
            return Err(invalid_rule(
                index,
                format!(
                    "scope pattern must be 1-{MAX_TRIGGER_SCOPE_PATTERN_BYTES} bytes without control characters"
                ),
            ));
        }
    }
    Ok(())
}

fn validate_action(action: &OutputTriggerAction, index: usize) -> Result<(), OutputTriggerError> {
    match action {
        OutputTriggerAction::Notify { title, body } => {
            validate_template(title, index)?;
            validate_template(body, index)?;
        }
        OutputTriggerAction::Bell => {}
        OutputTriggerAction::Highlight {
            range,
            color,
            label,
        } => {
            if color.trim().is_empty()
                || color.len() > MAX_TRIGGER_COLOR_BYTES
                || color
                    .chars()
                    .any(|character| character.is_control() || character.is_whitespace())
            {
                return Err(invalid_rule(
                    index,
                    format!(
                        "highlight color must be 1-{MAX_TRIGGER_COLOR_BYTES} bytes without whitespace or control characters"
                    ),
                ));
            }
            if let Some(label) = label {
                validate_template(label, index)?;
            }
            match range {
                OutputTriggerRange::Match => {}
                OutputTriggerRange::Capture { group } => {
                    if *group > MAX_TRIGGER_CAPTURE_GROUPS {
                        return Err(invalid_rule(
                            index,
                            format!(
                                "highlight capture group must be at most {MAX_TRIGGER_CAPTURE_GROUPS}"
                            ),
                        ));
                    }
                }
                OutputTriggerRange::Bytes { start, end } => {
                    if start >= end || *end > MAX_TRIGGER_MATCH_OUTPUT_BYTES {
                        return Err(invalid_rule(
                            index,
                            format!(
                                "highlight byte range must satisfy start < end <= {MAX_TRIGGER_MATCH_OUTPUT_BYTES}"
                            ),
                        ));
                    }
                }
            }
        }
        OutputTriggerAction::SetTitle { title } => validate_template(title, index)?,
        OutputTriggerAction::SendText { text } => validate_template(text, index)?,
        OutputTriggerAction::RunLocalCommand { command } => {
            validate_template(command, index)?;
            if command.trim().is_empty() {
                return Err(invalid_rule(
                    index,
                    "RunLocalCommand command must not be empty".to_owned(),
                ));
            }
        }
    }
    Ok(())
}

fn validate_template(template: &str, index: usize) -> Result<(), OutputTriggerError> {
    if template.len() > MAX_TRIGGER_TEMPLATE_BYTES || template.contains('\0') {
        return Err(invalid_rule(
            index,
            format!(
                "action template must be at most {MAX_TRIGGER_TEMPLATE_BYTES} bytes without NUL"
            ),
        ));
    }
    Ok(())
}

fn invalid_rule(index: usize, message: String) -> OutputTriggerError {
    OutputTriggerError::InvalidRule { index, message }
}

fn scope_matches(scope: &OutputTriggerScope, host: Option<&str>, group: Option<&str>) -> bool {
    let host_matches = scope.hosts.is_empty()
        || host.is_some_and(|host| {
            scope
                .hosts
                .iter()
                .any(|pattern| wildcard_match(pattern, host))
        });
    let group_matches = scope.groups.is_empty()
        || group.is_some_and(|group| {
            scope
                .groups
                .iter()
                .any(|pattern| wildcard_match(pattern, group))
        });
    host_matches && group_matches
}

fn wildcard_match(pattern: &str, value: &str) -> bool {
    let pattern = pattern.to_lowercase().chars().collect::<Vec<_>>();
    let value = value.to_lowercase().chars().collect::<Vec<_>>();
    let (mut pattern_index, mut value_index) = (0usize, 0usize);
    let mut star = None;
    let mut star_value = 0usize;
    while value_index < value.len() {
        if pattern_index < pattern.len()
            && (pattern[pattern_index] == '?' || pattern[pattern_index] == value[value_index])
        {
            pattern_index += 1;
            value_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == '*' {
            star = Some(pattern_index);
            pattern_index += 1;
            star_value = value_index;
        } else if let Some(star_index) = star {
            pattern_index = star_index + 1;
            star_value += 1;
            value_index = star_value;
        } else {
            return false;
        }
    }
    while pattern_index < pattern.len() && pattern[pattern_index] == '*' {
        pattern_index += 1;
    }
    pattern_index == pattern.len()
}

fn cooldown_elapsed(last: u64, now: u64, cooldown_ms: u64) -> bool {
    cooldown_ms == 0 || now >= last.saturating_add(cooldown_ms)
}

fn resolve_action(
    action: &OutputTriggerAction,
    captures: &[Option<String>],
    capture_spans: &[Option<OutputTriggerSpan>],
    match_span: OutputTriggerSpan,
    line: &str,
) -> (OutputTriggerAction, Option<OutputTriggerSpan>) {
    match action {
        OutputTriggerAction::Notify { title, body } => (
            OutputTriggerAction::Notify {
                title: expand_capture_template(title, captures),
                body: expand_capture_template(body, captures),
            },
            None,
        ),
        OutputTriggerAction::Bell => (OutputTriggerAction::Bell, None),
        OutputTriggerAction::Highlight {
            range,
            color,
            label,
        } => {
            let base = line
                .get(match_span.start..match_span.end)
                .unwrap_or_default();
            let highlight_span = match range {
                OutputTriggerRange::Match => match_span,
                OutputTriggerRange::Capture { group } => capture_spans
                    .get(*group)
                    .copied()
                    .flatten()
                    .unwrap_or(match_span),
                OutputTriggerRange::Bytes { start, end } => {
                    let start = clamp_char_boundary(base, (*start).min(base.len()));
                    let end = clamp_char_boundary(base, (*end).min(base.len()));
                    let (start, end) = if start <= end {
                        (start, end)
                    } else {
                        (end, start)
                    };
                    OutputTriggerSpan {
                        start: match_span.start + start,
                        end: match_span.start + end,
                    }
                }
            };
            (
                OutputTriggerAction::Highlight {
                    range: *range,
                    color: expand_capture_template(color, captures),
                    label: label
                        .as_ref()
                        .map(|label| expand_capture_template(label, captures)),
                },
                Some(highlight_span),
            )
        }
        OutputTriggerAction::SetTitle { title } => (
            OutputTriggerAction::SetTitle {
                title: expand_capture_template(title, captures),
            },
            None,
        ),
        OutputTriggerAction::SendText { text } => (
            OutputTriggerAction::SendText {
                text: expand_capture_template(text, captures),
            },
            None,
        ),
        OutputTriggerAction::RunLocalCommand { command } => (
            OutputTriggerAction::RunLocalCommand {
                command: expand_capture_template(command, captures),
            },
            None,
        ),
    }
}

fn push_capture(output: &mut String, captures: &[Option<String>], group: usize) {
    if let Some(Some(value)) = captures.get(group) {
        append_bounded_str(output, value, MAX_TRIGGER_EVENT_TEXT_BYTES);
    }
}

fn push_char_bounded(output: &mut String, character: char) {
    if output.len().saturating_add(character.len_utf8()) <= MAX_TRIGGER_EVENT_TEXT_BYTES {
        output.push(character);
    }
}

fn truncate_text(value: &str, max_bytes: usize) -> (String, bool) {
    if value.len() <= max_bytes {
        return (value.to_owned(), false);
    }
    let cut = clamp_char_boundary(value, max_bytes);
    (value[..cut].to_owned(), true)
}

fn clamp_char_boundary(value: &str, mut index: usize) -> usize {
    index = index.min(value.len());
    while index > 0 && !value.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn append_bounded_str(target: &mut String, value: &str, max_bytes: usize) -> bool {
    if target.len() >= max_bytes {
        return !value.is_empty();
    }
    let remaining = max_bytes - target.len();
    if value.len() <= remaining {
        target.push_str(value);
        false
    } else {
        let cut = clamp_char_boundary(value, remaining);
        target.push_str(&value[..cut]);
        true
    }
}

fn append_bounded_bytes(target: &mut Vec<u8>, value: &[u8], max_bytes: usize) -> bool {
    if target.len() >= max_bytes {
        return !value.is_empty();
    }
    let remaining = max_bytes - target.len();
    if value.len() <= remaining {
        target.extend_from_slice(value);
        false
    } else {
        target.extend_from_slice(&value[..remaining]);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_rule(id: &str, pattern: &str, actions: Vec<OutputTriggerAction>) -> OutputTriggerRule {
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

    fn bell_rule(id: &str, pattern: &str) -> OutputTriggerRule {
        test_rule(id, pattern, vec![OutputTriggerAction::Bell])
    }

    fn context<'a>(
        session_id: &'a str,
        host: Option<&'a str>,
        group: Option<&'a str>,
        now_ms: u64,
    ) -> OutputTriggerContext<'a> {
        OutputTriggerContext::new(session_id, host, group, now_ms)
    }

    #[test]
    fn capture_templates_are_safe_bounded_and_non_recursive() {
        let captures = vec![
            Some("ERROR: disk 95%".to_owned()),
            Some("disk".to_owned()),
            Some("95%".to_owned()),
            None,
        ];
        assert_eq!(
            expand_capture_template("$1 at \\2 (${2}) missing=${3}\\9$99", &captures),
            "disk at 95% (95%) missing="
        );
        assert_eq!(
            expand_capture_template("$$|\\\\|$1|\\1", &captures),
            "$|\\|disk|disk"
        );
        let injected = vec![
            Some("$2".to_owned()),
            Some("$2".to_owned()),
            Some("boom".to_owned()),
        ];
        assert_eq!(expand_capture_template("$1/${2}", &injected), "$2/boom");
        assert_eq!(expand_capture_template("end\\", &captures), "end\\");
        assert_eq!(
            expand_capture_template("dangling${", &captures),
            "dangling${"
        );
        let huge = "x".repeat(MAX_TRIGGER_TEMPLATE_BYTES);
        let expanded = expand_capture_template(&format!("{huge}$1$2$3"), &captures);
        assert!(expanded.len() <= MAX_TRIGGER_EVENT_TEXT_BYTES);
        assert!(expanded.is_char_boundary(expanded.len()));
    }

    #[test]
    fn rule_validation_enforces_limits_regex_size_and_duplicates() {
        let valid = bell_rule("ok", "ERROR: (.*)");
        assert!(valid.validate().is_ok());
        assert!(validate_trigger_rules(&[valid]).is_ok());

        let mut bad = bell_rule("", "ERROR");
        assert!(matches!(
            bad.validate(),
            Err(OutputTriggerError::InvalidRule { .. })
        ));
        bad.id = "bad\nid".to_owned();
        assert!(bad.validate().is_err());
        bad.id = "x".repeat(MAX_TRIGGER_RULE_ID_BYTES + 1);
        assert!(bad.validate().is_err());

        let mut bad = bell_rule("id", "");
        assert!(bad.validate().is_err());
        bad.pattern = "x".repeat(MAX_TRIGGER_PATTERN_BYTES + 1);
        assert!(bad.validate().is_err());
        bad.pattern = "(".to_owned();
        assert!(matches!(
            bad.validate(),
            Err(OutputTriggerError::InvalidRegex { .. })
        ));
        let nested = format!("{}a{}", "(".repeat(80), ")".repeat(80));
        bad.pattern = nested;
        assert!(matches!(
            bad.validate(),
            Err(OutputTriggerError::InvalidRegex { .. })
        ));
        assert!(matches!(
            bell_rule("large", "(?:a{1000}){1000}").validate(),
            Err(OutputTriggerError::InvalidRegex { .. })
        ));

        let mut bad = test_rule("actions", "x", Vec::new());
        assert!(bad.validate().is_err());
        bad.actions = vec![OutputTriggerAction::Bell; MAX_TRIGGER_ACTIONS + 1];
        assert!(bad.validate().is_err());
        bad.actions = vec![OutputTriggerAction::Bell];
        bad.delay_ms = MAX_TRIGGER_DELAY_MS + 1;
        assert!(bad.validate().is_err());
        bad.delay_ms = 0;
        bad.cooldown_ms = MAX_TRIGGER_DELAY_MS + 1;
        assert!(bad.validate().is_err());
        bad.cooldown_ms = 0;
        bad.scope.hosts = vec!["a".to_owned(); MAX_TRIGGER_SCOPE_PATTERNS + 1];
        assert!(bad.validate().is_err());
        bad.scope.hosts = vec!["x".repeat(MAX_TRIGGER_SCOPE_PATTERN_BYTES + 1)];
        assert!(bad.validate().is_err());

        let too_many_groups = format!("{}a", "()".repeat(MAX_TRIGGER_CAPTURE_GROUPS + 1));
        assert!(bell_rule("groups", &too_many_groups).validate().is_err());

        for action in [
            OutputTriggerAction::Notify {
                title: "t".to_owned(),
                body: "x".repeat(MAX_TRIGGER_TEMPLATE_BYTES + 1),
            },
            OutputTriggerAction::Highlight {
                range: OutputTriggerRange::Match,
                color: "bad color".to_owned(),
                label: None,
            },
            OutputTriggerAction::Highlight {
                range: OutputTriggerRange::Bytes { start: 5, end: 5 },
                color: "red".to_owned(),
                label: None,
            },
            OutputTriggerAction::Highlight {
                range: OutputTriggerRange::Capture {
                    group: MAX_TRIGGER_CAPTURE_GROUPS + 1,
                },
                color: "red".to_owned(),
                label: None,
            },
            OutputTriggerAction::RunLocalCommand {
                command: "   ".to_owned(),
            },
        ] {
            assert!(test_rule("action", "x", vec![action]).validate().is_err());
        }

        let rules = vec![bell_rule("dup", "a"), bell_rule("dup", "b")];
        assert!(matches!(
            validate_trigger_rules(&rules),
            Err(OutputTriggerError::DuplicateRuleId(id)) if id == "dup"
        ));
        let too_many = (0..=MAX_TRIGGER_RULES)
            .map(|index| bell_rule(&format!("r{index}"), "x"))
            .collect::<Vec<_>>();
        assert!(matches!(
            validate_trigger_rules(&too_many),
            Err(OutputTriggerError::TooManyRules { .. })
        ));

        let mut engine = OutputTriggerEngine::new(vec![bell_rule("keep", "a")]).expect("engine");
        assert!(engine.set_rules(rules).is_err());
        assert_eq!(engine.rules().len(), 1);
        assert_eq!(engine.rules()[0].id, "keep");
    }

    #[test]
    fn streaming_matches_across_chunks_lines_and_bytes_with_templates() {
        let rule = test_rule(
            "err",
            r"ERROR: (\w+) code=(\d+)",
            vec![
                OutputTriggerAction::Notify {
                    title: "$1".to_owned(),
                    body: "code \\2".to_owned(),
                },
                OutputTriggerAction::SetTitle {
                    title: "${1}-\\2".to_owned(),
                },
            ],
        );
        let mut engine = OutputTriggerEngine::new(vec![rule]).expect("engine");
        let ctx = context("s1", Some("web-01"), Some("prod"), 100);
        assert!(engine.feed(&ctx, "prefix ERR").is_empty());
        let events = engine.feed(&ctx, "OR: disk code=42\n");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].rule_id, "err");
        assert_eq!(events[0].session_id, "s1");
        assert_eq!(events[0].line, "prefix ERROR: disk code=42");
        assert_eq!(events[0].matched_text, "ERROR: disk code=42");
        assert_eq!(
            events[0].match_span,
            OutputTriggerSpan { start: 7, end: 26 }
        );
        assert_eq!(
            events[0].capture_spans[1],
            Some(OutputTriggerSpan { start: 14, end: 18 })
        );
        assert_eq!(
            events[0].action,
            OutputTriggerAction::Notify {
                title: "disk".to_owned(),
                body: "code 42".to_owned(),
            }
        );
        assert_eq!(
            events[1].action,
            OutputTriggerAction::SetTitle {
                title: "disk-42".to_owned(),
            }
        );

        assert!(engine.feed(&ctx, "no match here\n").is_empty());
        let events = engine.feed(&ctx, "ERROR: net code=7\nnext\nERROR: disk code=8\n");
        assert_eq!(events.len(), 4);
        assert_eq!(events[0].matched_text, "ERROR: net code=7");
        assert_eq!(
            events[0].action,
            OutputTriggerAction::Notify {
                title: "net".to_owned(),
                body: "code 7".to_owned(),
            }
        );
        assert_eq!(events[2].matched_text, "ERROR: disk code=8");

        let mut case_rule = bell_rule("case", "warn");
        case_rule.case_insensitive = true;
        let mut case_engine = OutputTriggerEngine::new(vec![case_rule]).expect("engine");
        assert_eq!(case_engine.feed(&ctx, "WARNing\n").len(), 1);

        let prompt_engine =
            OutputTriggerEngine::new(vec![bell_rule("prompt", "Prompt: (.*)")]).expect("engine");
        let mut prompt_engine = prompt_engine;
        assert!(prompt_engine.feed(&ctx, "Prompt: abc").is_empty());
        let flushed = prompt_engine.flush(&ctx);
        assert_eq!(flushed.len(), 1);
        assert_eq!(flushed[0].matched_text, "Prompt: abc");
        assert!(prompt_engine.flush(&ctx).is_empty());

        let mut byte_engine =
            OutputTriggerEngine::new(vec![bell_rule("ansi", "ERROR: red")]).expect("engine");
        assert!(byte_engine.feed_bytes(&ctx, b"\x1b[31mERR").is_empty());
        let events = byte_engine.feed_bytes(&ctx, b"OR: red\x1b[0m\r\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].line, "ERROR: red");
    }

    #[test]
    fn scope_once_cooldown_delay_and_session_cleanup_are_deterministic() {
        let mut scoped = bell_rule("scoped", "ALERT");
        scoped.scope = OutputTriggerScope {
            hosts: vec!["web-*".to_owned()],
            groups: vec!["prod".to_owned()],
        };
        let mut engine = OutputTriggerEngine::new(vec![scoped]).expect("engine");
        assert_eq!(
            engine
                .feed(&context("s", Some("web-01"), Some("prod"), 1), "ALERT\n")
                .len(),
            1
        );
        assert!(
            engine
                .feed(&context("s", Some("db-01"), Some("prod"), 2), "ALERT\n")
                .is_empty()
        );
        assert!(
            engine
                .feed(&context("s", Some("web-01"), Some("stage"), 3), "ALERT\n")
                .is_empty()
        );
        assert!(
            engine
                .feed(&context("s", None, None, 4), "ALERT\n")
                .is_empty()
        );
        assert!(OutputTriggerScope::default().matches(None, None));

        let mut once_rule = bell_rule("once", "ONCE");
        once_rule.once = true;
        let mut engine = OutputTriggerEngine::new(vec![once_rule]).expect("engine");
        let ctx = context("s1", None, None, 10);
        assert_eq!(engine.feed(&ctx, "ONCE\nONCE\n").len(), 1);
        assert!(engine.feed(&ctx, "ONCE\n").is_empty());
        assert_eq!(
            engine.feed(&context("s2", None, None, 11), "ONCE\n").len(),
            1
        );
        engine.close_session("s1");
        assert_eq!(engine.feed(&ctx, "ONCE\n").len(), 1);

        let mut cooldown_rule = bell_rule("cool", "COOL");
        cooldown_rule.cooldown_ms = 1_000;
        let mut engine = OutputTriggerEngine::new(vec![cooldown_rule]).expect("engine");
        assert_eq!(
            engine.feed(&context("s", None, None, 100), "COOL\n").len(),
            1
        );
        assert!(
            engine
                .feed(&context("s", None, None, 500), "COOL\n")
                .is_empty()
        );
        assert!(
            engine
                .feed(&context("s", None, None, 1_099), "COOL\n")
                .is_empty()
        );
        assert_eq!(
            engine
                .feed(&context("s", None, None, 1_100), "COOL\n")
                .len(),
            1
        );
        assert_eq!(
            engine.feed(&context("s2", None, None, 100), "COOL\n").len(),
            1
        );

        let mut delayed_rule = bell_rule("delayed", "DELAY");
        delayed_rule.delay_ms = 500;
        let mut engine = OutputTriggerEngine::new(vec![delayed_rule]).expect("engine");
        let ctx = context("s", None, None, 100);
        assert!(engine.feed(&ctx, "DELAY\n").is_empty());
        assert_eq!(engine.pending_event_count(), 1);
        assert!(engine.poll_due(599).is_empty());
        let due = engine.poll_due(600);
        assert_eq!(due.len(), 1);
        assert!(due[0].delayed);
        assert_eq!(due[0].triggered_at_ms, 100);
        assert_eq!(due[0].due_at_ms, 600);
        assert_eq!(engine.pending_event_count(), 0);

        assert!(engine.feed(&ctx, "DELAY\n").is_empty());
        assert_eq!(engine.pending_event_count(), 1);
        engine.close_session("s");
        assert_eq!(engine.pending_event_count(), 0);
        assert!(engine.poll_due(10_000).is_empty());
        assert_eq!(engine.session_count(), 0);
    }

    #[test]
    fn sensitive_pause_and_shutdown_clear_buffers_and_pending_events() {
        let mut delayed_rule = bell_rule("delay", "SECRET");
        delayed_rule.delay_ms = 500;
        let mut engine = OutputTriggerEngine::new(vec![delayed_rule]).expect("engine");
        let ctx = context("s", None, None, 100);
        assert!(engine.feed(&ctx, "SECRET\n").is_empty());
        assert_eq!(engine.pending_event_count(), 1);
        engine.feed(&ctx, "SEC");
        engine.set_sensitive_prompt("s", true);
        assert!(engine.is_sensitive_prompt("s"));
        assert_eq!(engine.pending_event_count(), 0);
        assert!(engine.feed(&ctx, "RET\n").is_empty());
        assert!(engine.flush(&ctx).is_empty());
        assert!(engine.poll_due(10_000).is_empty());
        engine.set_sensitive_prompt("s", false);
        assert!(!engine.is_sensitive_prompt("s"));
        assert_eq!(engine.feed(&ctx, "SECRET\n").len(), 0);
        assert_eq!(engine.pending_event_count(), 1);

        engine.set_paused(true);
        assert!(engine.is_paused());
        assert_eq!(engine.pending_event_count(), 0);
        assert!(engine.feed(&ctx, "SECRET\n").is_empty());
        engine.set_paused(false);
        assert!(!engine.is_paused());
        assert!(engine.feed(&ctx, "SECRET\n").is_empty());
        assert_eq!(engine.pending_event_count(), 1);
        engine.shutdown();
        assert_eq!(engine.session_count(), 0);
        assert_eq!(engine.pending_event_count(), 0);
        assert!(!engine.is_paused());
        assert_eq!(engine.rule_count(), 1);
    }

    #[test]
    fn highlight_ranges_and_run_local_command_only_emit_events() {
        let command_path = std::env::temp_dir().join(format!(
            "orbit-terminal-trigger-{}-{}.tmp",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default()
        ));
        let _ = std::fs::remove_file(&command_path);
        let rule = test_rule(
            "hl",
            r"ERROR: (\w+)",
            vec![
                OutputTriggerAction::Highlight {
                    range: OutputTriggerRange::Capture { group: 1 },
                    color: "red".to_owned(),
                    label: Some("[$1]".to_owned()),
                },
                OutputTriggerAction::Highlight {
                    range: OutputTriggerRange::Bytes { start: 0, end: 5 },
                    color: "#ffcc00".to_owned(),
                    label: None,
                },
                OutputTriggerAction::Highlight {
                    range: OutputTriggerRange::Match,
                    color: "blue".to_owned(),
                    label: None,
                },
                OutputTriggerAction::RunLocalCommand {
                    command: format!("touch '{}'", command_path.display()),
                },
            ],
        );
        let mut engine = OutputTriggerEngine::new(vec![rule]).expect("engine");
        let events = engine.feed(&context("s", None, None, 1), "ERROR: boom\n");
        assert_eq!(events.len(), 4);
        assert_eq!(
            events[0].highlight_span,
            Some(OutputTriggerSpan { start: 7, end: 11 })
        );
        assert_eq!(
            events[0].action,
            OutputTriggerAction::Highlight {
                range: OutputTriggerRange::Capture { group: 1 },
                color: "red".to_owned(),
                label: Some("[boom]".to_owned()),
            }
        );
        assert_eq!(
            events[1].highlight_span,
            Some(OutputTriggerSpan { start: 0, end: 5 })
        );
        assert_eq!(
            events[2].highlight_span,
            Some(OutputTriggerSpan { start: 0, end: 11 })
        );
        assert!(matches!(
            &events[3].action,
            OutputTriggerAction::RunLocalCommand { command }
                if command == &format!("touch '{}'", command_path.display())
        ));
        assert!(!command_path.exists());
        let _ = std::fs::remove_file(&command_path);
    }

    #[test]
    fn json_roundtrip_and_iterm2_subset_import_export() {
        let mut rule = test_rule(
            "rich",
            r"ERROR: (.*)",
            vec![
                OutputTriggerAction::Notify {
                    title: "Alert".to_owned(),
                    body: "\\1".to_owned(),
                },
                OutputTriggerAction::Highlight {
                    range: OutputTriggerRange::Capture { group: 1 },
                    color: "red".to_owned(),
                    label: Some("err".to_owned()),
                },
                OutputTriggerAction::SendText {
                    text: "retry\\r".to_owned(),
                },
            ],
        );
        rule.name = "Disk errors".to_owned();
        rule.scope = OutputTriggerScope {
            hosts: vec!["web-*".to_owned()],
            groups: vec!["prod".to_owned()],
        };
        rule.once = true;
        rule.delay_ms = 250;
        rule.cooldown_ms = 1_000;
        rule.case_insensitive = true;
        let rules = vec![rule.clone()];
        let json = export_rules_json(&rules).expect("export");
        assert!(json.contains("\"version\": 1"));
        assert!(json.contains("\"triggers\""));
        assert_eq!(import_rules_json(&json).expect("import"), rules);

        let mut engine = OutputTriggerEngine::from_json(&json).expect("engine from json");
        assert_eq!(engine.rules(), rules.as_slice());
        assert_eq!(
            import_rules_json(
                r#"{"Triggers":[
                    {"regex":"ERROR: (.+)","action":"Notify","parameter":"Failure: \\1"},
                    {"regex":"^DONE$","action":"Bell"},
                    {"regex":"WARN","action":"HighlightLine","parameter":"warn","caseSensitive":false},
                    {"regex":"^# (.+)","action":"SetTitle","parameter":"\\1"},
                    {"regex":"retry","action":"SendText","parameter":"yes"},
                    {"regex":"boom","action":"RunCommand","parameter":"logger \\0"},
                    {"regex":"ignored","action":"SendText","parameter":"x","enabled":false}
                ]}"#,
            )
            .expect("iterm2 import")
            .len(),
            7
        );
        let iterm_rules = import_rules_json(
            r#"{"triggers":[
                {"regex":"ERROR: (.+)","action":"Notify","parameter":"Failure: \\1"},
                {"regex":"WARN","action":"HighlightLine","parameter":"warn"},
                {"regex":"^# (.+)","action":"SetTitle","parameter":"\\1"},
                {"regex":"retry","action":"SendText","parameter":"yes"},
                {"regex":"boom","action":"RunCommand","parameter":"logger \\0"}
            ]}"#,
        )
        .expect("iterm2 rules");
        assert_eq!(iterm_rules[0].id, "iterm2-trigger-1");
        assert_eq!(
            iterm_rules[0].actions,
            vec![OutputTriggerAction::Notify {
                title: "iTerm2 Trigger 1".to_owned(),
                body: "Failure: \\1".to_owned(),
            }]
        );
        assert_eq!(
            iterm_rules[1].actions,
            vec![OutputTriggerAction::Highlight {
                range: OutputTriggerRange::Match,
                color: "yellow".to_owned(),
                label: Some("warn".to_owned()),
            }]
        );
        assert_eq!(
            iterm_rules[2].actions,
            vec![OutputTriggerAction::SetTitle {
                title: "\\1".to_owned(),
            }]
        );
        assert_eq!(
            iterm_rules[4].actions,
            vec![OutputTriggerAction::RunLocalCommand {
                command: "logger \\0".to_owned(),
            }]
        );
        let mut iterm_engine = OutputTriggerEngine::new(iterm_rules).expect("engine");
        let events = iterm_engine.feed(&context("s", None, None, 1), "ERROR: disk full\n");
        assert_eq!(
            events[0].action,
            OutputTriggerAction::Notify {
                title: "iTerm2 Trigger 1".to_owned(),
                body: "Failure: disk full".to_owned(),
            }
        );

        assert!(matches!(
            import_rules_json(
                r#"[{"regex":"x","action":"OpenURL","parameter":"https://example.com"}]"#
            ),
            Err(OutputTriggerError::UnsupportedItermAction(action)) if action == "OpenURL"
        ));
        assert!(matches!(
            import_rules_json("{not-json"),
            Err(OutputTriggerError::InvalidJson(_))
        ));
        assert!(matches!(
            import_rules_json(
                r#"[{"pattern":"a","id":"dup","actions":[{"type":"bell"}]},
                    {"pattern":"b","id":"dup","actions":[{"type":"bell"}]}]"#
            ),
            Err(OutputTriggerError::DuplicateRuleId(id)) if id == "dup"
        ));
        let old_rules = engine.rules().to_vec();
        assert!(engine.import_json("{bad").is_err());
        assert_eq!(engine.rules(), old_rules.as_slice());
        assert_eq!(engine.export_json().expect("export engine"), json);
    }

    #[test]
    fn output_capacity_limits_bound_lines_matches_events_pending_and_sessions() {
        let mut engine =
            OutputTriggerEngine::new(vec![bell_rule("line", "ERROR: (.*)")]).expect("engine");
        let long_line = format!(
            "ERROR: {}\n",
            "a".repeat(MAX_TRIGGER_MATCH_OUTPUT_BYTES * 2)
        );
        let events = engine.feed(&context("s", None, None, 1), &long_line);
        assert_eq!(events.len(), 1);
        assert!(events[0].line.len() <= MAX_TRIGGER_MATCH_OUTPUT_BYTES);
        assert!(events[0].line_truncated);
        assert!(events[0].matched_text.len() <= MAX_TRIGGER_EVENT_TEXT_BYTES);
        assert!(events[0].matched_truncated);
        assert_eq!(events[0].action, OutputTriggerAction::Bell);
        assert_eq!(
            engine
                .feed(&context("s", None, None, 2), "ERROR: after\n")
                .len(),
            1
        );

        let mut matches_engine =
            OutputTriggerEngine::new(vec![bell_rule("m", "a")]).expect("engine");
        let line = format!("{}\n", "a".repeat(100));
        let events = matches_engine.feed(&context("s", None, None, 1), &line);
        assert_eq!(events.len(), MAX_TRIGGER_MATCHES_PER_LINE);
        assert!(events.len() <= MAX_TRIGGER_EVENTS_PER_BATCH);

        let mut delayed = bell_rule("d", "D");
        delayed.delay_ms = 1_000;
        let mut pending_engine = OutputTriggerEngine::new(vec![delayed]).expect("engine");
        let payload = "D\n".repeat(300);
        pending_engine.feed(&context("p", None, None, 10), &payload);
        assert!(pending_engine.pending_event_count() <= MAX_TRIGGER_PENDING_EVENTS);
        pending_engine.feed(&context("p", None, None, 11), &"D\n".repeat(100));
        assert!(pending_engine.pending_event_count() <= MAX_TRIGGER_PENDING_EVENTS);
        let due = pending_engine.poll_due(2_000);
        assert!(due.len() <= MAX_TRIGGER_EVENTS_PER_BATCH);
        assert!(due.len() <= MAX_TRIGGER_PENDING_EVENTS);
        assert!(pending_engine.pending_event_count() <= MAX_TRIGGER_PENDING_EVENTS);

        let mut sessions_engine =
            OutputTriggerEngine::new(vec![bell_rule("s", "X")]).expect("engine");
        for index in 0..=MAX_TRIGGER_SESSIONS {
            sessions_engine.feed(
                &context(&format!("s{index}"), None, None, index as u64),
                "X\n",
            );
            assert!(sessions_engine.session_count() <= MAX_TRIGGER_SESSIONS);
        }
        assert_eq!(sessions_engine.session_count(), MAX_TRIGGER_SESSIONS);
    }
}

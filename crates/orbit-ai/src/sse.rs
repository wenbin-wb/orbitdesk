use serde_json::Value;
use thiserror::Error;

use crate::error::{AiError, AiResult};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SseFrame {
    pub event: Option<String>,
    pub data: String,
}

#[derive(Debug, Error)]
enum SseDecodeError {
    #[error("SSE frame is not valid UTF-8")]
    InvalidUtf8,
}

/// Incremental SSE decoder that keeps partial UTF-8 and CRLF frames across chunks.
#[derive(Debug, Default)]
pub struct SseDecoder {
    buffer: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &[u8]) -> AiResult<Vec<SseFrame>> {
        self.buffer.extend_from_slice(chunk);
        let mut frames = Vec::new();
        while let Some(newline) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let mut line = self.buffer[..newline].to_vec();
            self.buffer.drain(..=newline);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line = String::from_utf8(line)
                .map_err(|_| AiError::InvalidSse(SseDecodeError::InvalidUtf8.to_string()))?;
            self.process_line(&line, &mut frames)?;
        }
        Ok(frames)
    }

    pub fn finish(&mut self) -> AiResult<Vec<SseFrame>> {
        let mut frames = Vec::new();
        if !self.buffer.is_empty() {
            let line = std::mem::take(&mut self.buffer);
            let line = String::from_utf8(line)
                .map_err(|_| AiError::InvalidSse(SseDecodeError::InvalidUtf8.to_string()))?;
            self.process_line(line.trim_end_matches('\r'), &mut frames)?;
        }
        self.flush(&mut frames);
        Ok(frames)
    }

    fn process_line(&mut self, line: &str, frames: &mut Vec<SseFrame>) -> AiResult<()> {
        if line.is_empty() {
            self.flush(frames);
            return Ok(());
        }
        if line.starts_with(':') {
            return Ok(());
        }
        if let Some(value) = line.strip_prefix("event:") {
            self.event = Some(value.trim().to_owned());
        } else if let Some(value) = line.strip_prefix("data:") {
            self.data
                .push(value.strip_prefix(' ').unwrap_or(value).to_owned());
        } else if line == "data" {
            self.data.push(String::new());
        }
        Ok(())
    }

    fn flush(&mut self, frames: &mut Vec<SseFrame>) {
        if self.data.is_empty() {
            self.event = None;
            return;
        }
        let data = self.data.join("\n");
        frames.push(SseFrame {
            event: self.event.take(),
            data,
        });
        self.data.clear();
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    Delta {
        content: String,
    },
    ToolCallDelta {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments: String,
    },
    Finish {
        reason: Option<String>,
    },
    Usage(TokenUsage),
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct TokenUsage {
    #[serde(default)]
    pub prompt_tokens: Option<u64>,
    #[serde(default)]
    pub completion_tokens: Option<u64>,
    #[serde(default)]
    pub total_tokens: Option<u64>,
}

pub(crate) fn parse_stream_events(frame: &SseFrame) -> AiResult<Vec<StreamEvent>> {
    if frame.event.as_deref() == Some("done") || frame.data.trim() == "[DONE]" {
        return Ok(vec![StreamEvent::Done]);
    }
    let value: Value = serde_json::from_str(&frame.data)
        .map_err(|error| AiError::InvalidSse(format!("invalid JSON data: {error}")))?;
    if let Some(error) = value.get("error") {
        return Err(AiError::InvalidResponse(error.to_string()));
    }
    let mut events = Vec::new();
    if let Some(usage) = value.get("usage").filter(|usage| !usage.is_null()) {
        events.push(StreamEvent::Usage(parse_usage(usage)));
    }
    if let Some(choice) = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
    {
        if let Some(delta) = choice.get("delta") {
            if let Some(content) = delta.get("content").and_then(Value::as_str)
                && !content.is_empty()
            {
                events.push(StreamEvent::Delta {
                    content: content.to_owned(),
                });
            }
            if let Some(tool_calls) = delta.get("tool_calls").and_then(Value::as_array) {
                for tool_call in tool_calls {
                    let index =
                        tool_call.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let id = tool_call
                        .get("id")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    let function = tool_call.get("function");
                    let name = function
                        .and_then(|value| value.get("name"))
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    let arguments = function
                        .and_then(|value| value.get("arguments"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    events.push(StreamEvent::ToolCallDelta {
                        index,
                        id,
                        name,
                        arguments,
                    });
                }
            }
        }
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            events.push(StreamEvent::Finish {
                reason: Some(reason.to_owned()),
            });
        }
    }
    Ok(events)
}

fn parse_usage(value: &Value) -> TokenUsage {
    TokenUsage {
        prompt_tokens: value.get("prompt_tokens").and_then(Value::as_u64),
        completion_tokens: value.get("completion_tokens").and_then(Value::as_u64),
        total_tokens: value.get("total_tokens").and_then(Value::as_u64),
    }
}

use std::time::Duration;

use thiserror::Error;

use crate::emulator::{
    TerminalConfig, TerminalConfigError, TerminalEmulator, TerminalSize, TerminalSnapshot,
};

const MAX_CAST_INPUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_CAST_EVENTS: usize = 200_000;
const MAX_CAST_EVENT_BYTES: usize = 1024 * 1024;
const MAX_CAST_DURATION_SECONDS: f64 = 7.0 * 24.0 * 60.0 * 60.0;
const MAX_CAST_DIMENSION: u64 = 1_000;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum AsciicastError {
    #[error("asciicast 文件超过 16 MiB 上限")]
    TooLarge,
    #[error("asciicast 头部无效: {0}")]
    InvalidHeader(String),
    #[error("asciicast 事件无效: {0}")]
    InvalidEvent(String),
    #[error("asciicast 终端尺寸无效")]
    InvalidSize,
    #[error("asciicast 事件数量超过上限")]
    TooManyEvents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsciicastEventKind {
    Output,
    Input,
    Resize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AsciicastEvent {
    pub time: f64,
    pub kind: AsciicastEventKind,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AsciicastRecording {
    pub width: u16,
    pub height: u16,
    pub title: Option<String>,
    pub events: Vec<AsciicastEvent>,
}

impl AsciicastRecording {
    pub fn duration(&self) -> f64 {
        self.events.last().map(|event| event.time).unwrap_or(0.0)
    }
}

pub fn parse_asciicast(input: &str) -> Result<AsciicastRecording, AsciicastError> {
    if input.len() > MAX_CAST_INPUT_BYTES {
        return Err(AsciicastError::TooLarge);
    }
    let mut lines = input.lines().filter(|line| !line.trim().is_empty());
    let header_line = lines
        .next()
        .ok_or_else(|| AsciicastError::InvalidHeader("缺少头部".to_owned()))?;
    let header: serde_json::Value = serde_json::from_str(header_line)
        .map_err(|error| AsciicastError::InvalidHeader(error.to_string()))?;
    let object = header
        .as_object()
        .ok_or_else(|| AsciicastError::InvalidHeader("头部不是 JSON 对象".to_owned()))?;
    if object.get("version").and_then(serde_json::Value::as_u64) != Some(2) {
        return Err(AsciicastError::InvalidHeader(
            "仅支持 asciicast v2".to_owned(),
        ));
    }
    let width = object
        .get("width")
        .and_then(serde_json::Value::as_u64)
        .filter(|value| (1..=MAX_CAST_DIMENSION).contains(value))
        .and_then(|value| u16::try_from(value).ok())
        .ok_or(AsciicastError::InvalidSize)?;
    let height = object
        .get("height")
        .and_then(serde_json::Value::as_u64)
        .filter(|value| (1..=MAX_CAST_DIMENSION).contains(value))
        .and_then(|value| u16::try_from(value).ok())
        .ok_or(AsciicastError::InvalidSize)?;
    let title = object
        .get("title")
        .and_then(serde_json::Value::as_str)
        .map(|value| value.chars().take(512).collect());

    let mut events = Vec::new();
    let mut last_time = 0.0f64;
    let mut total_data_bytes = 0usize;
    for (line_index, line) in lines.enumerate() {
        if events.len() >= MAX_CAST_EVENTS {
            return Err(AsciicastError::TooManyEvents);
        }
        let value: serde_json::Value = serde_json::from_str(line).map_err(|error| {
            AsciicastError::InvalidEvent(format!("第 {} 行: {error}", line_index + 2))
        })?;
        let array = value.as_array().ok_or_else(|| {
            AsciicastError::InvalidEvent(format!("第 {} 行不是数组", line_index + 2))
        })?;
        if array.len() < 3 {
            return Err(AsciicastError::InvalidEvent(format!(
                "第 {} 行事件字段不足",
                line_index + 2
            )));
        }
        let time = array[0].as_f64().filter(|time| time.is_finite());
        let Some(time) = time.filter(|time| *time >= 0.0 && *time <= MAX_CAST_DURATION_SECONDS)
        else {
            return Err(AsciicastError::InvalidEvent(format!(
                "第 {} 行时间无效",
                line_index + 2
            )));
        };
        let time = time.max(last_time);
        last_time = time;
        let kind = match array[1].as_str() {
            Some("o") => AsciicastEventKind::Output,
            Some("i") => AsciicastEventKind::Input,
            Some("r") => AsciicastEventKind::Resize,
            _ => {
                return Err(AsciicastError::InvalidEvent(format!(
                    "第 {} 行事件类型无效",
                    line_index + 2
                )));
            }
        };
        let data = array[2]
            .as_str()
            .ok_or_else(|| {
                AsciicastError::InvalidEvent(format!("第 {} 行事件数据不是字符串", line_index + 2))
            })?
            .to_owned();
        if data.len() > MAX_CAST_EVENT_BYTES {
            return Err(AsciicastError::InvalidEvent(format!(
                "第 {} 行事件超过 1 MiB",
                line_index + 2
            )));
        }
        total_data_bytes = total_data_bytes.saturating_add(data.len());
        if total_data_bytes > MAX_CAST_INPUT_BYTES {
            return Err(AsciicastError::TooLarge);
        }
        if kind == AsciicastEventKind::Resize {
            parse_cast_size(&data).ok_or_else(|| {
                AsciicastError::InvalidEvent(format!("第 {} 行终端尺寸无效", line_index + 2))
            })?;
        }
        events.push(AsciicastEvent { time, kind, data });
    }
    Ok(AsciicastRecording {
        width,
        height,
        title,
        events,
    })
}

#[derive(Debug)]
pub struct AsciicastPlayer {
    recording: AsciicastRecording,
    emulator: TerminalEmulator,
    next_event: usize,
    position: f64,
    finished: bool,
}

impl AsciicastPlayer {
    pub fn new(recording: AsciicastRecording) -> Result<Self, TerminalConfigError> {
        let emulator = TerminalEmulator::new(TerminalConfig {
            size: TerminalSize::new(recording.width, recording.height)?,
            scrollback: 10_000,
        })?;
        let finished = recording.events.is_empty();
        Ok(Self {
            recording,
            emulator,
            next_event: 0,
            position: 0.0,
            finished,
        })
    }

    pub fn title(&self) -> Option<&str> {
        self.recording.title.as_deref()
    }

    pub fn duration(&self) -> f64 {
        self.recording.duration()
    }

    pub fn position(&self) -> f64 {
        self.position
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn snapshot(&self) -> TerminalSnapshot {
        self.emulator.snapshot()
    }

    pub fn seek(&mut self, seconds: f64) -> Result<(), TerminalConfigError> {
        let target = seconds.clamp(0.0, self.duration());
        self.emulator = TerminalEmulator::new(TerminalConfig {
            size: TerminalSize::new(self.recording.width, self.recording.height)?,
            scrollback: 10_000,
        })?;
        self.next_event = 0;
        self.position = target;
        self.finished = false;
        self.apply_events_through(target);
        Ok(())
    }

    pub fn advance(&mut self, delta: Duration) -> bool {
        if self.finished {
            return false;
        }
        let target = (self.position + delta.as_secs_f64()).min(self.duration());
        let changed = self.apply_events_through(target);
        self.position = target;
        if self.next_event >= self.recording.events.len() {
            self.finished = true;
        }
        changed || self.finished
    }

    fn apply_events_through(&mut self, target: f64) -> bool {
        let mut changed = false;
        while let Some(event) = self.recording.events.get(self.next_event) {
            if event.time > target + 1e-9 {
                break;
            }
            match event.kind {
                AsciicastEventKind::Output => {
                    self.emulator.feed(event.data.as_bytes());
                    changed = true;
                }
                AsciicastEventKind::Resize => {
                    if let Some(size) = parse_cast_size(&event.data)
                        && self.emulator.resize(size).is_ok()
                    {
                        changed = true;
                    }
                }
                AsciicastEventKind::Input => {}
            }
            self.next_event += 1;
        }
        changed
    }
}

fn parse_cast_size(value: &str) -> Option<TerminalSize> {
    let (columns, rows) = value.split_once('x')?;
    let columns = columns.parse::<u16>().ok()?;
    let rows = rows.parse::<u16>().ok()?;
    if u64::from(columns) > MAX_CAST_DIMENSION || u64::from(rows) > MAX_CAST_DIMENSION {
        return None;
    }
    TerminalSize::new(columns, rows).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v2_and_applies_output_resize_and_seek() {
        let input = concat!(
            "{\"version\":2,\"width\":4,\"height\":2,\"title\":\"demo\"}\n",
            "[0.0,\"o\",\"hello \"]\n",
            "[0.25,\"r\",\"6x3\"]\n",
            "[0.5,\"o\",\"world\"]\n",
            "[0.75,\"i\",\"ignored\"]\n"
        );
        let recording = parse_asciicast(input).expect("recording");
        assert_eq!(recording.duration(), 0.75);
        let mut player = AsciicastPlayer::new(recording).expect("player");
        player.advance(Duration::from_millis(100));
        let snapshot = player.snapshot();
        assert_eq!((snapshot.size.cols, snapshot.size.rows), (4, 2));
        assert_eq!(snapshot.cells[0].character, 'h');
        assert!(!player.is_finished());

        player.advance(Duration::from_millis(500));
        let snapshot = player.snapshot();
        assert_eq!((snapshot.size.cols, snapshot.size.rows), (6, 3));
        assert!(snapshot.cells.iter().any(|cell| cell.character == 'd'));

        player.seek(0.2).expect("seek");
        let snapshot = player.snapshot();
        assert_eq!((snapshot.size.cols, snapshot.size.rows), (4, 2));
        assert_eq!(snapshot.cells[0].character, 'h');
    }

    #[test]
    fn rejects_invalid_headers_events_and_oversized_dimensions() {
        assert!(matches!(
            parse_asciicast(""),
            Err(AsciicastError::InvalidHeader(_))
        ));
        assert!(matches!(
            parse_asciicast("{\"version\":1,\"width\":80,\"height\":24}"),
            Err(AsciicastError::InvalidHeader(_))
        ));
        assert_eq!(
            parse_asciicast("{\"version\":2,\"width\":0,\"height\":24}"),
            Err(AsciicastError::InvalidSize)
        );
        let invalid_event = concat!(
            "{\"version\":2,\"width\":80,\"height\":24}\n",
            "[\"bad\",\"o\",\"x\"]\n"
        );
        assert!(matches!(
            parse_asciicast(invalid_event),
            Err(AsciicastError::InvalidEvent(_))
        ));
        let invalid_resize = concat!(
            "{\"version\":2,\"width\":80,\"height\":24}\n",
            "[0.0,\"r\",\"0x0\"]\n"
        );
        assert!(matches!(
            parse_asciicast(invalid_resize),
            Err(AsciicastError::InvalidEvent(_))
        ));
    }
}

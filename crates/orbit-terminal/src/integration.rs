use std::time::{SystemTime, UNIX_EPOCH};

const MAX_RECENT_CWDS: usize = 32;
const MAX_CWD_CHARS: usize = 4_096;
const MAX_CWD_URI_BYTES: usize = 8_192;
const MAX_COMMAND_BLOCKS: usize = 256;
const MAX_COMMAND_CHARS: usize = 8_192;
const MAX_OUTPUT_CHARS: usize = 128 * 1024;
const MAX_INPUT_RAW_BYTES: usize = 32 * 1024;
const MAX_OUTPUT_RAW_BYTES: usize = 256 * 1024;
const MAX_HINT_BYTES: usize = 32 * 1024;
const MAX_TOTAL_BLOCK_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TerminalPoint {
    pub line: i64,
    pub column: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TerminalRange {
    pub start: TerminalPoint,
    pub end: TerminalPoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandBlockStatus {
    Prompt,
    Input,
    Running,
    Succeeded,
    Failed,
    Interrupted,
    Aborted,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandBlock {
    pub id: u64,
    pub command: String,
    pub command_truncated: bool,
    pub output: String,
    pub output_truncated: bool,
    pub output_range: TerminalRange,
    pub cwd: Option<String>,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub exit_code: Option<i32>,
    pub status: CommandBlockStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandHistoryEntry {
    pub block_id: u64,
    pub command: String,
    pub cwd: Option<String>,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub exit_code: Option<i32>,
    pub status: CommandBlockStatus,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandReplaySummary {
    pub total_blocks: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub interrupted: usize,
    pub aborted: usize,
    pub unknown: usize,
    pub total_output_bytes: usize,
    pub last_exit_code: Option<i32>,
    pub current_cwd: Option<String>,
    pub active_block_id: Option<u64>,
    pub history_paused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenPhase {
    Prompt,
    Input,
    Running,
}

#[derive(Debug)]
struct OpenCommandBlock {
    id: u64,
    phase: OpenPhase,
    input_start: Option<TerminalPoint>,
    output_start: Option<TerminalPoint>,
    cwd: Option<String>,
    started_at_ms: i64,
    command_hint: Option<String>,
    command: String,
    command_truncated: bool,
    input_raw: Vec<u8>,
    input_truncated: bool,
    output_raw: Vec<u8>,
    output_truncated: bool,
}

impl OpenCommandBlock {
    fn new(id: u64, phase: OpenPhase, cwd: Option<String>) -> Self {
        Self {
            id,
            phase,
            input_start: None,
            output_start: None,
            cwd,
            started_at_ms: now_ms(),
            command_hint: None,
            command: String::new(),
            command_truncated: false,
            input_raw: Vec::new(),
            input_truncated: false,
            output_raw: Vec::new(),
            output_truncated: false,
        }
    }
}

#[derive(Debug)]
pub(crate) struct CommandIntegration {
    cwd: Option<String>,
    recent_cwds: Vec<String>,
    blocks: Vec<CommandBlock>,
    open: Option<OpenCommandBlock>,
    next_id: u64,
    history_paused: bool,
}

impl Default for CommandIntegration {
    fn default() -> Self {
        Self {
            cwd: None,
            recent_cwds: Vec::new(),
            blocks: Vec::new(),
            open: None,
            next_id: 1,
            history_paused: false,
        }
    }
}

impl CommandIntegration {
    pub(crate) fn cwd(&self) -> Option<&str> {
        self.cwd.as_deref()
    }

    pub(crate) fn recent_cwds(&self) -> &[String] {
        &self.recent_cwds
    }

    pub(crate) fn command_blocks(&self) -> &[CommandBlock] {
        &self.blocks
    }

    pub(crate) fn active_command_block(&self, cursor: TerminalPoint) -> Option<CommandBlock> {
        let open = self.open.as_ref()?;
        let output_range = self.open_output_range(open, cursor);
        let (command, command_truncated) = self.open_command(open);
        let (output, output_truncated) = match open.phase {
            OpenPhase::Running => {
                clean_and_bound(&open.output_raw, open.output_truncated, MAX_OUTPUT_CHARS)
            }
            OpenPhase::Prompt | OpenPhase::Input => (String::new(), false),
        };
        Some(CommandBlock {
            id: open.id,
            command,
            command_truncated,
            output,
            output_truncated,
            output_range,
            cwd: open.cwd.clone(),
            started_at_ms: open.started_at_ms,
            ended_at_ms: None,
            exit_code: None,
            status: open_status(open.phase),
        })
    }

    pub(crate) fn command_history(&self) -> Vec<CommandHistoryEntry> {
        self.blocks
            .iter()
            .map(|block| CommandHistoryEntry {
                block_id: block.id,
                command: block.command.clone(),
                cwd: block.cwd.clone(),
                started_at_ms: block.started_at_ms,
                ended_at_ms: block.ended_at_ms.unwrap_or(block.started_at_ms),
                exit_code: block.exit_code,
                status: block.status,
            })
            .collect()
    }

    pub(crate) fn replay_summary(&self) -> CommandReplaySummary {
        let mut summary = CommandReplaySummary {
            total_blocks: self.blocks.len(),
            current_cwd: self.cwd.clone(),
            active_block_id: self.open.as_ref().map(|open| open.id),
            history_paused: self.history_paused,
            ..CommandReplaySummary::default()
        };
        for block in &self.blocks {
            summary.total_output_bytes = summary
                .total_output_bytes
                .saturating_add(block.output.len());
            summary.last_exit_code = block.exit_code;
            match block.status {
                CommandBlockStatus::Succeeded => summary.succeeded += 1,
                CommandBlockStatus::Failed => summary.failed += 1,
                CommandBlockStatus::Interrupted => summary.interrupted += 1,
                CommandBlockStatus::Aborted => summary.aborted += 1,
                CommandBlockStatus::Unknown => summary.unknown += 1,
                CommandBlockStatus::Prompt
                | CommandBlockStatus::Input
                | CommandBlockStatus::Running => {}
            }
        }
        summary
    }

    pub(crate) fn set_history_paused(&mut self, paused: bool) {
        self.history_paused = paused;
        if paused {
            self.open = None;
        }
    }

    pub(crate) fn history_paused(&self) -> bool {
        self.history_paused
    }

    pub(crate) fn capture_terminal_bytes(&mut self, bytes: &[u8]) {
        if self.history_paused {
            return;
        }
        let Some(open) = self.open.as_mut() else {
            return;
        };
        match open.phase {
            OpenPhase::Prompt => {}
            OpenPhase::Input => append_bounded(
                &mut open.input_raw,
                bytes,
                &mut open.input_truncated,
                MAX_INPUT_RAW_BYTES,
            ),
            OpenPhase::Running => append_bounded(
                &mut open.output_raw,
                bytes,
                &mut open.output_truncated,
                MAX_OUTPUT_RAW_BYTES,
            ),
        }
    }

    pub(crate) fn handle_osc(&mut self, payload: &[u8], cursor: TerminalPoint) -> bool {
        let Some((code_raw, rest)) = payload.split_once(|byte| *byte == b';') else {
            return is_integration_code(payload.trim_ascii());
        };
        let code = code_raw.trim_ascii();
        if code == b"7" {
            if let Ok(path) = parse_file_uri(rest) {
                self.record_cwd(path);
            }
            return true;
        }
        if !is_integration_code(code) {
            return false;
        }
        if self.history_paused {
            return true;
        }
        let (marker_raw, parameters) = match rest.split_once(|byte| *byte == b';') {
            Some((marker, parameters)) => (marker.trim_ascii(), Some(parameters)),
            None => (rest.trim_ascii(), None),
        };
        match marker_raw {
            b"A" | b"a" => self.begin_prompt(cursor),
            b"B" | b"b" => self.begin_input(cursor),
            b"C" | b"c" => self.begin_running(cursor),
            b"D" | b"d" => {
                let exit_code = parameters.and_then(parse_exit_code);
                self.finish_block(cursor, exit_code);
            }
            b"E" | b"e" => {
                if let Some(parameters) = parameters
                    && let Some(hint) = decode_command_hint(parameters)
                    && let Some(open) = self.open.as_mut()
                {
                    open.command_hint = Some(hint);
                }
            }
            _ => {}
        }
        true
    }

    fn record_cwd(&mut self, path: String) {
        self.cwd = Some(path.clone());
        self.recent_cwds.retain(|existing| existing != &path);
        self.recent_cwds.insert(0, path);
        self.recent_cwds.truncate(MAX_RECENT_CWDS);
    }

    fn begin_prompt(&mut self, cursor: TerminalPoint) {
        if let Some(open) = self.open.take()
            && open.phase == OpenPhase::Running
        {
            let block = finalize_block(open, cursor, None, true);
            self.push_block(block);
        }
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.open = Some(OpenCommandBlock::new(
            id,
            OpenPhase::Prompt,
            self.cwd.clone(),
        ));
    }

    fn begin_input(&mut self, cursor: TerminalPoint) {
        if self
            .open
            .as_ref()
            .is_some_and(|open| open.phase == OpenPhase::Running)
        {
            let open = self.open.take().expect("checked open block");
            let block = finalize_block(open, cursor, None, true);
            self.push_block(block);
        }
        if self.open.is_none() {
            let id = self.next_id;
            self.next_id = self.next_id.saturating_add(1);
            self.open = Some(OpenCommandBlock::new(
                id,
                OpenPhase::Input,
                self.cwd.clone(),
            ));
        }
        if let Some(open) = self.open.as_mut() {
            open.phase = OpenPhase::Input;
            open.input_start = Some(cursor);
            open.input_raw.clear();
            open.input_truncated = false;
            open.command = String::new();
            open.command_truncated = false;
        }
    }

    fn begin_running(&mut self, cursor: TerminalPoint) {
        if self.open.is_none() {
            let id = self.next_id;
            self.next_id = self.next_id.saturating_add(1);
            self.open = Some(OpenCommandBlock::new(
                id,
                OpenPhase::Running,
                self.cwd.clone(),
            ));
        }
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if open.phase != OpenPhase::Running {
            let (command, truncated) = command_from_open(open);
            open.command = command;
            open.command_truncated = truncated;
        } else if open.output_start.is_some() {
            open.output_start = Some(cursor);
            open.output_raw.clear();
            open.output_truncated = false;
            return;
        }
        open.phase = OpenPhase::Running;
        open.output_start = Some(cursor);
        open.output_raw.clear();
        open.output_truncated = false;
    }

    fn finish_block(&mut self, cursor: TerminalPoint, exit_code: Option<i32>) {
        let Some(open) = self.open.take() else {
            return;
        };
        if open.phase == OpenPhase::Prompt
            && open.command_hint.is_none()
            && open.input_start.is_none()
            && open.output_start.is_none()
        {
            return;
        }
        let block = finalize_block(open, cursor, exit_code, false);
        self.push_block(block);
    }

    fn push_block(&mut self, block: CommandBlock) {
        self.blocks.push(block);
        let mut total_bytes = self.blocks.iter().map(block_weight).sum::<usize>();
        while self.blocks.len() > 1
            && (self.blocks.len() > MAX_COMMAND_BLOCKS || total_bytes > MAX_TOTAL_BLOCK_BYTES)
        {
            let removed = self.blocks.remove(0);
            total_bytes = total_bytes.saturating_sub(block_weight(&removed));
        }
    }

    fn open_command(&self, open: &OpenCommandBlock) -> (String, bool) {
        if open.phase == OpenPhase::Running && !open.command.is_empty() {
            return (open.command.clone(), open.command_truncated);
        }
        command_from_open(open)
    }

    fn open_output_range(&self, open: &OpenCommandBlock, cursor: TerminalPoint) -> TerminalRange {
        TerminalRange {
            start: open.output_start.or(open.input_start).unwrap_or(cursor),
            end: cursor,
        }
    }
}

fn block_weight(block: &CommandBlock) -> usize {
    block.command.len().saturating_add(block.output.len())
}

fn open_status(phase: OpenPhase) -> CommandBlockStatus {
    match phase {
        OpenPhase::Prompt => CommandBlockStatus::Prompt,
        OpenPhase::Input => CommandBlockStatus::Input,
        OpenPhase::Running => CommandBlockStatus::Running,
    }
}

fn command_from_open(open: &OpenCommandBlock) -> (String, bool) {
    if let Some(hint) = &open.command_hint {
        return bound_chars(hint.clone(), MAX_COMMAND_CHARS);
    }
    let (cleaned, cleaned_truncated) =
        clean_and_bound(&open.input_raw, open.input_truncated, MAX_COMMAND_CHARS);
    let trimmed = cleaned.trim().to_owned();
    (trimmed, cleaned_truncated)
}

fn finalize_block(
    open: OpenCommandBlock,
    cursor: TerminalPoint,
    exit_code: Option<i32>,
    aborted: bool,
) -> CommandBlock {
    let output_range = TerminalRange {
        start: open.output_start.or(open.input_start).unwrap_or(cursor),
        end: cursor,
    };
    let (command, command_truncated) = if !open.command.is_empty() || open.command_truncated {
        (open.command, open.command_truncated)
    } else {
        command_from_open(&open)
    };
    let (output, output_truncated) =
        clean_and_bound(&open.output_raw, open.output_truncated, MAX_OUTPUT_CHARS);
    let ended_at_ms = now_ms().max(open.started_at_ms);
    let status = if aborted {
        CommandBlockStatus::Aborted
    } else {
        match exit_code {
            Some(0) => CommandBlockStatus::Succeeded,
            Some(130 | 143) => CommandBlockStatus::Interrupted,
            Some(_) => CommandBlockStatus::Failed,
            None => CommandBlockStatus::Unknown,
        }
    };
    CommandBlock {
        id: open.id,
        command,
        command_truncated,
        output,
        output_truncated,
        output_range,
        cwd: open.cwd,
        started_at_ms: open.started_at_ms,
        ended_at_ms: Some(ended_at_ms),
        exit_code,
        status,
    }
}

fn is_integration_code(code: &[u8]) -> bool {
    matches!(code, b"133" | b"633" | b"601")
}

fn parse_exit_code(parameters: &[u8]) -> Option<i32> {
    let token = parameters.split(|byte| *byte == b';').next()?.trim_ascii();
    let token = token
        .strip_prefix(b"exit=")
        .or_else(|| token.strip_prefix(b"EXIT="))
        .unwrap_or(token);
    let code = std::str::from_utf8(token).ok()?.parse::<i32>().ok()?;
    (0..=255).contains(&code).then_some(code)
}

fn decode_command_hint(raw: &[u8]) -> Option<String> {
    if raw.is_empty() || raw.len() > MAX_HINT_BYTES {
        return None;
    }
    let decoded = percent_decode(raw).unwrap_or_else(|| raw.to_vec());
    let text = String::from_utf8_lossy(&decoded);
    let text = text.replace('\0', "");
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (bounded, _) = bound_chars(text.to_owned(), MAX_COMMAND_CHARS);
    Some(bounded)
}

fn parse_file_uri(raw: &[u8]) -> Result<String, ()> {
    if raw.is_empty() || raw.len() > MAX_CWD_URI_BYTES {
        return Err(());
    }
    if raw.iter().any(|byte| *byte < 0x20 || *byte == 0x7f) {
        return Err(());
    }
    if raw.len() < 8 || !raw[..7].eq_ignore_ascii_case(b"file://") {
        return Err(());
    }
    let remainder = &raw[7..];
    let slash = remainder.iter().position(|byte| *byte == b'/').ok_or(())?;
    let authority = &remainder[..slash];
    let path = &remainder[slash..];
    if !valid_file_uri_authority(authority) {
        return Err(());
    }
    if path.iter().any(|byte| matches!(*byte, b'?' | b'#' | b'\\')) {
        return Err(());
    }
    let decoded = percent_decode(path).ok_or(())?;
    if decoded.is_empty()
        || decoded[0] != b'/'
        || decoded
            .iter()
            .any(|byte| *byte < 0x20 || *byte == 0x7f || *byte == b'\\')
    {
        return Err(());
    }
    let decoded = String::from_utf8(decoded).map_err(|_| ())?;
    if decoded.chars().count() > MAX_CWD_CHARS {
        return Err(());
    }
    let trimmed = decoded.trim_end_matches('/');
    let normalized = if trimmed.is_empty() {
        "/".to_owned()
    } else {
        trimmed.to_owned()
    };
    if normalized != "/" {
        for component in normalized[1..].split('/') {
            if component.is_empty() || component == "." || component == ".." {
                return Err(());
            }
        }
    }
    Ok(normalized)
}

fn valid_file_uri_authority(authority: &[u8]) -> bool {
    if authority.is_empty() || authority.eq_ignore_ascii_case(b"localhost") {
        return true;
    }
    if let Some(inner) = authority
        .strip_prefix(b"[")
        .and_then(|value| value.strip_suffix(b"]"))
    {
        return !inner.is_empty()
            && inner
                .iter()
                .all(|byte| byte.is_ascii_hexdigit() || matches!(*byte, b':' | b'.'));
    }
    authority.iter().any(u8::is_ascii_alphanumeric)
        && authority
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'.' | b'-' | b'_'))
}

fn percent_decode(raw: &[u8]) -> Option<Vec<u8>> {
    let mut decoded = Vec::with_capacity(raw.len());
    let mut index = 0;
    while index < raw.len() {
        let byte = raw[index];
        if byte == b'%' {
            let high = *raw.get(index + 1)?;
            let low = *raw.get(index + 2)?;
            let high = hex_value(high)?;
            let low = hex_value(low)?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(byte);
            index += 1;
        }
    }
    Some(decoded)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn append_bounded(target: &mut Vec<u8>, bytes: &[u8], truncated: &mut bool, max: usize) {
    let remaining = max.saturating_sub(target.len());
    if bytes.len() > remaining {
        *truncated = true;
    }
    target.extend_from_slice(&bytes[..bytes.len().min(remaining)]);
}

fn bound_chars(mut value: String, max: usize) -> (String, bool) {
    if value.chars().count() <= max {
        return (value, false);
    }
    let cut = value
        .char_indices()
        .nth(max)
        .map_or(value.len(), |(index, _)| index);
    value.truncate(cut);
    (value, true)
}

fn clean_and_bound(raw: &[u8], raw_truncated: bool, max: usize) -> (String, bool) {
    let cleaned = clean_terminal_output(raw);
    let truncated = raw_truncated || cleaned.chars().count() > max;
    let cleaned = cleaned.trim_end_matches(['\r', '\n']).to_owned();
    let (cleaned, cut) = bound_chars(cleaned, max);
    (cleaned, truncated || cut)
}

pub(crate) fn clean_terminal_output(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    for next in chars.by_ref() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                Some('(') | Some(')') | Some('*') | Some('+') => {
                    chars.next();
                }
                _ => {}
            },
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    let line_start = output.rfind('\n').map_or(0, |index| index + 1);
                    output.truncate(line_start);
                }
            }
            '\u{8}' => {
                if !output.is_empty() && !output.ends_with('\n') {
                    output.pop();
                }
            }
            '\u{7}' | '\u{b}' | '\u{c}' => {}
            other => output.push(other),
        }
    }
    output
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cursor(line: i64, column: usize) -> TerminalPoint {
        TerminalPoint { line, column }
    }

    #[test]
    fn parses_valid_and_rejects_malicious_file_uris() {
        assert_eq!(
            parse_file_uri(b"file://host.example/home/%E7%94%A8%E6%88%B7").unwrap(),
            "/home/用户"
        );
        assert_eq!(parse_file_uri(b"file:///tmp/work/").unwrap(), "/tmp/work");
        assert_eq!(parse_file_uri(b"file://localhost/").unwrap(), "/");
        for invalid in [
            b"".as_slice(),
            b"http://host/tmp",
            b"file://host",
            b"file://host/../etc",
            b"file://host/%2e%2e/etc",
            b"file://host/%2E%2E/etc",
            b"file://host/tmp//double",
            b"file://host/tmp/%00null",
            b"file://host/tmp/%0Aline",
            b"file://host/tmp/%5Cbackslash",
            b"file://user@host/tmp",
            b"file://host/tmp?query",
            b"file://host/tmp#fragment",
            b"file://host/tmp/%ZZ",
            b"file://host/tmp/%FF",
        ] {
            assert!(parse_file_uri(invalid).is_err(), "{invalid:?}");
        }
        let oversized = format!("file://host/{}", "a".repeat(MAX_CWD_URI_BYTES + 10));
        assert!(parse_file_uri(oversized.as_bytes()).is_err());
    }

    #[test]
    fn tracks_cwd_history_and_ignores_invalid_updates() {
        let mut integration = CommandIntegration::default();
        assert!(integration.handle_osc(b"7;file://host/home/ops", cursor(1, 0)));
        assert_eq!(integration.cwd(), Some("/home/ops"));
        integration.handle_osc(b"7;file://host/srv/app/", cursor(1, 0));
        integration.handle_osc(b"7;file://host/home/ops", cursor(1, 0));
        assert_eq!(
            integration.recent_cwds(),
            &["/home/ops".to_owned(), "/srv/app".to_owned()]
        );
        integration.handle_osc(b"7;file://host/%2e%2e/etc", cursor(1, 0));
        assert_eq!(integration.cwd(), Some("/home/ops"));
        assert_eq!(integration.recent_cwds().len(), 2);
        for index in 0..(MAX_RECENT_CWDS + 10) {
            let uri = format!("7;file://host/work/{index}");
            integration.handle_osc(uri.as_bytes(), cursor(1, 0));
        }
        assert_eq!(integration.cwd(), Some("/work/41"));
        assert_eq!(integration.recent_cwds().len(), MAX_RECENT_CWDS);
        assert_eq!(integration.recent_cwds()[0], "/work/41");
        assert_eq!(integration.recent_cwds().last().unwrap(), "/work/10");
    }

    #[test]
    fn builds_bounded_command_blocks_with_ranges_and_exit_status() {
        let mut integration = CommandIntegration::default();
        integration.handle_osc(b"7;file://host/srv/app", cursor(0, 0));
        integration.handle_osc(b"133;A", cursor(0, 0));
        integration.handle_osc(b"133;B", cursor(0, 4));
        integration.capture_terminal_bytes(b"echo hello\r\n");
        integration.handle_osc(b"133;C", cursor(1, 0));
        integration.capture_terminal_bytes(b"\x1b[32mhello\x1b[0m\r\n");
        integration.handle_osc(b"133;D;0", cursor(2, 0));
        let blocks = integration.command_blocks();
        assert_eq!(blocks.len(), 1);
        let block = &blocks[0];
        assert_eq!(block.command, "echo hello");
        assert_eq!(block.output, "hello");
        assert_eq!(
            block.output_range,
            TerminalRange {
                start: cursor(1, 0),
                end: cursor(2, 0),
            }
        );
        assert_eq!(block.cwd.as_deref(), Some("/srv/app"));
        assert_eq!(block.exit_code, Some(0));
        assert_eq!(block.status, CommandBlockStatus::Succeeded);
        assert!(
            block
                .ended_at_ms
                .is_some_and(|ended| ended >= block.started_at_ms)
        );

        integration.handle_osc(b"133;A", cursor(2, 0));
        integration.handle_osc(b"133;B", cursor(2, 4));
        integration.capture_terminal_bytes(b"false\r\n");
        integration.handle_osc(b"133;C", cursor(3, 0));
        integration.capture_terminal_bytes(b"failed\r\n");
        integration.handle_osc(b"133;D;7", cursor(4, 0));
        integration.handle_osc(b"133;A", cursor(4, 0));
        integration.handle_osc(b"133;B", cursor(4, 4));
        integration.capture_terminal_bytes(b"sleep 99\r\n");
        integration.handle_osc(b"133;C", cursor(5, 0));
        integration.capture_terminal_bytes(b"partial");
        integration.handle_osc(b"133;D;130", cursor(5, 7));
        let summary = integration.replay_summary();
        assert_eq!(summary.total_blocks, 3);
        assert_eq!(summary.succeeded, 1);
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.interrupted, 1);
        assert_eq!(summary.last_exit_code, Some(130));
        assert_eq!(integration.command_history().len(), 3);
        assert_eq!(integration.command_history()[1].command, "false");

        integration.handle_osc(b"133;A", cursor(5, 7));
        integration.handle_osc(b"133;B", cursor(5, 8));
        integration.capture_terminal_bytes(b"echo aborted\r\n");
        integration.handle_osc(b"133;C", cursor(6, 0));
        integration.capture_terminal_bytes(b"partial output");
        integration.handle_osc(b"133;A", cursor(6, 14));
        let aborted = integration.command_blocks().last().unwrap();
        assert_eq!(aborted.command, "echo aborted");
        assert_eq!(aborted.output, "partial output");
        assert_eq!(aborted.status, CommandBlockStatus::Aborted);
        assert_eq!(integration.replay_summary().aborted, 1);
    }

    #[test]
    fn tolerates_633_601_variants_explicit_command_and_malformed_markers() {
        let mut integration = CommandIntegration::default();
        integration.handle_osc(b"133", cursor(0, 0));
        integration.handle_osc(b"133;Z;ignored", cursor(0, 0));
        integration.handle_osc(b"633;A;ignored=1", cursor(0, 0));
        integration.handle_osc(b"633;B", cursor(0, 2));
        integration.handle_osc(b"633;E;printf 'a;b'", cursor(0, 2));
        integration.handle_osc(b"may-not-be-valid", cursor(0, 2));
        // Non-integration payloads must be left to the terminal.
        assert!(!integration.handle_osc(b"2;title", cursor(0, 2)));
        integration.handle_osc(b"633;C", cursor(1, 0));
        integration.capture_terminal_bytes(b"a;b\r\n");
        integration.handle_osc(b"633;D;exit=0", cursor(2, 0));

        integration.handle_osc(b"601;A", cursor(2, 0));
        integration.handle_osc(b"601;B", cursor(2, 2));
        integration.capture_terminal_bytes(b"pwd\r\n");
        integration.handle_osc(b"601;C", cursor(3, 0));
        integration.capture_terminal_bytes(b"/tmp\r\n");
        integration.handle_osc(b"601;D", cursor(4, 0));

        let blocks = integration.command_blocks();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].command, "printf 'a;b'");
        assert_eq!(blocks[0].output, "a;b");
        assert_eq!(blocks[0].status, CommandBlockStatus::Succeeded);
        assert_eq!(blocks[1].command, "pwd");
        assert_eq!(blocks[1].status, CommandBlockStatus::Unknown);
        assert_eq!(blocks[1].exit_code, None);
    }

    #[test]
    fn active_blocks_and_sensitive_prompt_pause_stay_bounded() {
        let mut integration = CommandIntegration::default();
        integration.handle_osc(b"133;A", cursor(0, 0));
        integration.handle_osc(b"133;B", cursor(0, 1));
        integration.capture_terminal_bytes(b"tail -f app.log\r\n");
        let active = integration
            .active_command_block(cursor(1, 0))
            .expect("active block");
        assert_eq!(active.command, "tail -f app.log");
        assert_eq!(active.status, CommandBlockStatus::Input);
        integration.handle_osc(b"133;C", cursor(1, 0));
        integration.capture_terminal_bytes(&b"x".repeat(MAX_OUTPUT_RAW_BYTES + 1024));
        let active = integration
            .active_command_block(cursor(1, MAX_OUTPUT_RAW_BYTES))
            .expect("active block");
        assert!(active.output_truncated);
        assert_eq!(active.output.chars().count(), MAX_OUTPUT_CHARS);

        integration.set_history_paused(true);
        assert!(integration.history_paused());
        assert!(integration.active_command_block(cursor(2, 0)).is_none());
        integration.handle_osc(b"133;A", cursor(2, 0));
        integration.handle_osc(b"133;B", cursor(2, 1));
        integration.capture_terminal_bytes(b"secret-command\r\n");
        integration.handle_osc(b"133;C", cursor(3, 0));
        integration.handle_osc(b"133;D;0", cursor(4, 0));
        assert!(integration.command_blocks().is_empty());
        integration.handle_osc(b"7;file://host/tmp", cursor(4, 0));
        assert_eq!(integration.cwd(), Some("/tmp"));

        integration.set_history_paused(false);
        integration.handle_osc(b"133;A", cursor(4, 0));
        integration.handle_osc(b"133;B", cursor(4, 1));
        integration.capture_terminal_bytes(b"echo ok\r\n");
        integration.handle_osc(b"133;C", cursor(5, 0));
        integration.capture_terminal_bytes(b"ok\r\n");
        integration.handle_osc(b"133;D;0", cursor(6, 0));
        assert_eq!(integration.command_blocks().len(), 1);
        assert_eq!(integration.command_blocks()[0].command, "echo ok");

        for index in 0..MAX_COMMAND_BLOCKS + 10 {
            integration.handle_osc(b"133;A", cursor(6, 0));
            integration.handle_osc(b"133;B", cursor(6, 1));
            let command = format!("echo {index}\r\n");
            integration.capture_terminal_bytes(command.as_bytes());
            integration.handle_osc(b"133;C", cursor(7, 0));
            integration.capture_terminal_bytes(b"ok\r\n");
            integration.handle_osc(b"133;D;0", cursor(8, 0));
        }
        assert_eq!(integration.command_blocks().len(), MAX_COMMAND_BLOCKS);
        assert_eq!(
            integration.command_blocks().last().unwrap().command,
            format!("echo {}", MAX_COMMAND_BLOCKS + 9)
        );
    }

    #[test]
    fn oversized_command_and_total_history_budget_remain_bounded() {
        let mut integration = CommandIntegration::default();
        integration.handle_osc(b"133;A", cursor(0, 0));
        integration.handle_osc(b"133;B", cursor(0, 1));
        integration.capture_terminal_bytes(&b"a".repeat(MAX_INPUT_RAW_BYTES + 64));
        integration.handle_osc(b"133;C", cursor(1, 0));
        integration.capture_terminal_bytes(b"ok\r\n");
        integration.handle_osc(b"133;D;0", cursor(2, 0));
        let block = integration.command_blocks().last().unwrap();
        assert!(block.command_truncated);
        assert_eq!(block.command.chars().count(), MAX_COMMAND_CHARS);
        assert_eq!(block.output, "ok");

        let mut integration = CommandIntegration::default();
        for id in 0..64 {
            integration.push_block(CommandBlock {
                id,
                command: "cmd".to_owned(),
                command_truncated: false,
                output: "x".repeat(MAX_OUTPUT_CHARS),
                output_truncated: false,
                output_range: TerminalRange::default(),
                cwd: None,
                started_at_ms: 0,
                ended_at_ms: Some(1),
                exit_code: Some(0),
                status: CommandBlockStatus::Succeeded,
            });
        }
        assert!(integration.command_blocks().len() < 64);
        assert!(
            integration
                .command_blocks()
                .iter()
                .map(block_weight)
                .sum::<usize>()
                <= MAX_TOTAL_BLOCK_BYTES
        );
        assert_eq!(integration.command_blocks().last().unwrap().id, 63);
    }
}

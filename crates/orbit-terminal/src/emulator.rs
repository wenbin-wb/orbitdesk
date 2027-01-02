use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, Processor};

use crate::images::{
    KittyGraphicsState, MAX_IMAGE_COUNT, MAX_IMAGE_PROTOCOL_BYTES, MAX_IMAGE_STORAGE_BYTES,
    MAX_SIXEL_PAYLOAD_BYTES, TerminalImage, TerminalImageOp, finish_kitty_apc, parse_iterm_osc,
    parse_sixel_dcs,
};
use crate::integration::{
    CommandBlock, CommandHistoryEntry, CommandIntegration, CommandReplaySummary, TerminalPoint,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
}

impl TerminalSize {
    pub fn new(cols: u16, rows: u16) -> Result<Self, TerminalConfigError> {
        if cols == 0 || rows == 0 {
            return Err(TerminalConfigError::ZeroDimension);
        }
        Ok(Self { cols, rows })
    }
}

impl Default for TerminalSize {
    fn default() -> Self {
        Self { cols: 80, rows: 24 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalConfigError {
    ZeroDimension,
}

impl std::fmt::Display for TerminalConfigError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ZeroDimension => formatter.write_str("terminal dimensions must be non-zero"),
        }
    }
}

impl std::error::Error for TerminalConfigError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalConfig {
    pub size: TerminalSize,
    pub scrollback: usize,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            size: TerminalSize::default(),
            scrollback: 10_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmulatorEvent {
    Title(String),
    ResetTitle,
    Bell,
    ClipboardStore(String),
    PtyWrite(String),
}

#[derive(Clone, Default)]
struct Listener {
    events: Arc<Mutex<Vec<EmulatorEvent>>>,
}

impl Listener {
    fn new() -> Self {
        Self::default()
    }

    fn drain(&self) -> Vec<EmulatorEvent> {
        self.events
            .lock()
            .map(|mut events| std::mem::take(&mut *events))
            .unwrap_or_default()
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let event = match event {
            Event::Title(title) => EmulatorEvent::Title(title),
            Event::ResetTitle => EmulatorEvent::ResetTitle,
            Event::Bell => EmulatorEvent::Bell,
            Event::ClipboardStore(_, text) => EmulatorEvent::ClipboardStore(text),
            Event::PtyWrite(text) => EmulatorEvent::PtyWrite(text),
            _ => return,
        };
        if let Ok(mut events) = self.events.lock() {
            events.push(event);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalCell {
    pub character: char,
    pub foreground: Color,
    pub background: Color,
    pub flags: Flags,
    pub zerowidth: Vec<char>,
    pub hyperlink: Option<String>,
}

impl Default for TerminalCell {
    fn default() -> Self {
        Self {
            character: ' ',
            foreground: Color::Named(alacritty_terminal::vte::ansi::NamedColor::Foreground),
            background: Color::Named(alacritty_terminal::vte::ansi::NamedColor::Background),
            flags: Flags::empty(),
            zerowidth: Vec::new(),
            hyperlink: None,
        }
    }
}

impl TerminalCell {
    fn from_cell(cell: &Cell) -> Self {
        Self {
            character: cell.c,
            foreground: cell.fg,
            background: cell.bg,
            flags: cell.flags,
            zerowidth: cell.zerowidth().map(<[char]>::to_vec).unwrap_or_default(),
            hyperlink: cell.hyperlink().map(|link| link.uri().to_owned()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalCursor {
    pub line: i32,
    pub column: usize,
    pub visible: bool,
    pub shape: CursorShape,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSnapshot {
    pub size: TerminalSize,
    pub cells: Vec<TerminalCell>,
    pub cursor: TerminalCursor,
    pub display_offset: usize,
    pub alternate_screen: bool,
    pub bracketed_paste: bool,
    pub application_cursor: bool,
    pub cwd: Option<String>,
    pub recent_cwds: Vec<String>,
    pub command_blocks: Vec<CommandBlock>,
    pub active_command_block: Option<CommandBlock>,
    pub images: Vec<TerminalImage>,
}

impl TerminalSnapshot {
    pub fn cell(&self, row: usize, column: usize) -> Option<&TerminalCell> {
        if row >= usize::from(self.size.rows) || column >= usize::from(self.size.cols) {
            return None;
        }
        self.cells.get(row * usize::from(self.size.cols) + column)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSearchMatch {
    pub line: i32,
    pub column: usize,
    pub width: usize,
}

const MAX_SEARCH_MATCHES: usize = 1_000;
const MAX_OSC_BYTES: usize = 64 * 1024;

enum TerminalInputState {
    Ground,
    Escape,
    Osc(OscInput),
    Apc(ControlInput),
    Dcs(ControlInput),
}

struct OscInput {
    raw: Vec<u8>,
    payload: Vec<u8>,
    overflow: bool,
    escape_pending: bool,
}

struct ControlInput {
    raw: Vec<u8>,
    payload: Vec<u8>,
    limit: usize,
    overflow: bool,
    escape_pending: bool,
}

impl ControlInput {
    fn new(introducer: &[u8], limit: usize) -> Self {
        Self {
            raw: introducer.to_vec(),
            payload: Vec::new(),
            limit,
            overflow: false,
            escape_pending: false,
        }
    }

    fn append_raw(&mut self, bytes: &[u8]) {
        if self.overflow {
            return;
        }
        if self.raw.len().saturating_add(bytes.len()) > self.limit {
            self.overflow = true;
            self.raw.clear();
            self.payload.clear();
            return;
        }
        self.raw.extend_from_slice(bytes);
    }

    fn append_payload(&mut self, bytes: &[u8]) {
        if self.overflow {
            return;
        }
        if self.payload.len().saturating_add(bytes.len()) > self.limit {
            self.overflow = true;
            self.raw.clear();
            self.payload.clear();
            return;
        }
        self.raw.extend_from_slice(bytes);
        self.payload.extend_from_slice(bytes);
    }

    fn finish(&mut self, terminator: &[u8]) {
        self.append_raw(terminator);
    }
}

impl OscInput {
    fn new() -> Self {
        Self {
            raw: vec![0x1b, b']'],
            payload: Vec::new(),
            overflow: false,
            escape_pending: false,
        }
    }

    fn append_raw(&mut self, bytes: &[u8]) {
        if self.overflow {
            return;
        }
        if self.raw.len().saturating_add(bytes.len()) > MAX_OSC_BYTES {
            self.mark_overflow();
            return;
        }
        self.raw.extend_from_slice(bytes);
    }

    fn append_payload(&mut self, bytes: &[u8]) {
        if self.overflow {
            return;
        }
        if self.payload.len().saturating_add(bytes.len()) > MAX_OSC_BYTES {
            self.mark_overflow();
            return;
        }
        self.raw.extend_from_slice(bytes);
        self.payload.extend_from_slice(bytes);
    }

    fn mark_overflow(&mut self) {
        self.overflow = true;
        self.raw.clear();
        self.payload.clear();
    }
}

pub struct TerminalEmulator {
    term: Term<Listener>,
    processor: Processor,
    listener: Listener,
    size: TerminalSize,
    input_state: TerminalInputState,
    integration: CommandIntegration,
    images: Vec<TerminalImage>,
    next_image_id: u64,
    kitty_images: KittyGraphicsState,
}

#[derive(Debug, Clone, Copy)]
struct TerminalDimensions {
    columns: usize,
    screen_lines: usize,
}

impl TerminalDimensions {
    const fn new(columns: usize, screen_lines: usize) -> Self {
        Self {
            columns,
            screen_lines,
        }
    }
}

impl Dimensions for TerminalDimensions {
    fn total_lines(&self) -> usize {
        self.screen_lines
    }

    fn screen_lines(&self) -> usize {
        self.screen_lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

impl std::fmt::Debug for TerminalEmulator {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TerminalEmulator")
            .field("size", &self.size)
            .field("display_offset", &self.term.grid().display_offset())
            .finish_non_exhaustive()
    }
}

impl TerminalEmulator {
    pub fn new(config: TerminalConfig) -> Result<Self, TerminalConfigError> {
        TerminalSize::new(config.size.cols, config.size.rows)?;
        let listener = Listener::new();
        let term_config = TermConfig {
            scrolling_history: config.scrollback,
            ..TermConfig::default()
        };
        let dimensions =
            TerminalDimensions::new(usize::from(config.size.cols), usize::from(config.size.rows));
        let term = Term::new(term_config, &dimensions, listener.clone());
        Ok(Self {
            term,
            processor: Processor::new(),
            listener,
            size: config.size,
            input_state: TerminalInputState::Ground,
            integration: CommandIntegration::default(),
            images: Vec::new(),
            next_image_id: 1,
            kitty_images: KittyGraphicsState::default(),
        })
    }

    fn process_terminal_bytes(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.integration.capture_terminal_bytes(bytes);
        self.processor.advance(&mut self.term, bytes);
        let topmost = i64::from(self.term.grid().topmost_line().0);
        self.images.retain(|image| image.anchor.line >= topmost);
    }

    fn cursor_point(&self) -> TerminalPoint {
        let point = self.term.grid().cursor.point;
        TerminalPoint {
            line: i64::from(point.line.0),
            column: point.column.0,
        }
    }

    fn finish_osc(&mut self, osc: OscInput, _bell_terminated: bool) {
        if osc.overflow {
            return;
        }
        let mut handled = self
            .integration
            .handle_osc(&osc.payload, self.cursor_point());
        if !handled && osc.payload.starts_with(b"1337;File=") {
            let cursor = self.cursor_point();
            let size = self.size;
            if let Some(operation) =
                parse_iterm_osc(&osc.payload, cursor, size, &mut self.next_image_id)
            {
                self.apply_image_operation(operation);
            }
            handled = true;
        }
        if !handled {
            self.process_terminal_bytes(&osc.raw);
        }
    }

    fn finish_apc(&mut self, apc: ControlInput) {
        if apc.overflow {
            return;
        }
        if apc.payload.starts_with(b"G") {
            let cursor = self.cursor_point();
            if let Some(operation) = finish_kitty_apc(
                &apc.payload,
                &mut self.kitty_images,
                cursor,
                &mut self.next_image_id,
            ) {
                self.apply_image_operation(operation);
            }
            return;
        }
        self.process_terminal_bytes(&apc.raw);
    }

    fn finish_dcs(&mut self, dcs: ControlInput) {
        if dcs.overflow {
            return;
        }
        let is_sixel = dcs
            .payload
            .iter()
            .take(64)
            .position(|byte| *byte == b'q')
            .is_some_and(|index| {
                dcs.payload[..index]
                    .iter()
                    .all(|byte| byte.is_ascii_digit() || *byte == b';')
            });
        if is_sixel {
            let cursor = self.cursor_point();
            if let Some(operation) = parse_sixel_dcs(&dcs.payload, cursor, &mut self.next_image_id)
            {
                self.apply_image_operation(operation);
            }
            return;
        }
        self.process_terminal_bytes(&dcs.raw);
    }

    fn apply_image_operation(&mut self, operation: TerminalImageOp) {
        match operation {
            TerminalImageOp::Insert(image) => {
                self.images.push(image);
                while self.images.len() > MAX_IMAGE_COUNT {
                    self.images.remove(0);
                }
                while self
                    .images
                    .iter()
                    .map(|image| image.bytes.len())
                    .sum::<usize>()
                    > MAX_IMAGE_STORAGE_BYTES
                    && !self.images.is_empty()
                {
                    self.images.remove(0);
                }
            }
            TerminalImageOp::Delete {
                protocol,
                protocol_image_id,
                placement_id,
            } => {
                self.images.retain(|image| {
                    if image.protocol != protocol {
                        return true;
                    }
                    if protocol_image_id == 0 && placement_id == 0 {
                        return false;
                    }
                    if protocol_image_id != 0 && image.protocol_image_id != protocol_image_id {
                        return true;
                    }
                    if placement_id != 0 && image.placement_id != placement_id {
                        return true;
                    }
                    false
                });
            }
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut state = std::mem::replace(&mut self.input_state, TerminalInputState::Ground);
        let mut index = 0usize;
        while index < bytes.len() {
            match state {
                TerminalInputState::Ground => {
                    let rest = &bytes[index..];
                    if let Some(escape) = rest.iter().position(|byte| *byte == 0x1b) {
                        self.process_terminal_bytes(&rest[..escape]);
                        state = TerminalInputState::Escape;
                        index += escape + 1;
                    } else {
                        self.process_terminal_bytes(rest);
                        index = bytes.len();
                    }
                }
                TerminalInputState::Escape => {
                    let byte = bytes[index];
                    index += 1;
                    if byte == b']' {
                        state = TerminalInputState::Osc(OscInput::new());
                    } else if byte == b'_' {
                        state = TerminalInputState::Apc(ControlInput::new(
                            b"\x1b_",
                            MAX_IMAGE_PROTOCOL_BYTES + 64,
                        ));
                    } else if byte == b'P' {
                        state = TerminalInputState::Dcs(ControlInput::new(
                            b"\x1bP",
                            MAX_SIXEL_PAYLOAD_BYTES + 64,
                        ));
                    } else if byte == 0x1b {
                        self.process_terminal_bytes(&[0x1b]);
                    } else {
                        self.process_terminal_bytes(&[0x1b, byte]);
                        state = TerminalInputState::Ground;
                    }
                }
                TerminalInputState::Osc(mut osc) => {
                    let mut finished = None;
                    while index < bytes.len() {
                        let byte = bytes[index];
                        index += 1;
                        if osc.escape_pending {
                            osc.escape_pending = false;
                            if byte == b'\\' {
                                osc.append_raw(b"\x1b\\");
                                finished = Some(false);
                                break;
                            }
                            osc.append_payload(&[0x1b]);
                        }
                        match byte {
                            0x07 => {
                                osc.append_raw(&[0x07]);
                                finished = Some(true);
                                break;
                            }
                            0x1b => osc.escape_pending = true,
                            0x9c => {
                                osc.append_raw(&[0x9c]);
                                finished = Some(false);
                                break;
                            }
                            _ => osc.append_payload(&[byte]),
                        }
                    }
                    if let Some(bell_terminated) = finished {
                        self.finish_osc(osc, bell_terminated);
                        state = TerminalInputState::Ground;
                    } else {
                        state = TerminalInputState::Osc(osc);
                    }
                }
                TerminalInputState::Apc(mut apc) => loop {
                    if index >= bytes.len() {
                        state = TerminalInputState::Apc(apc);
                        break;
                    }
                    let byte = bytes[index];
                    index += 1;
                    if apc.escape_pending {
                        apc.escape_pending = false;
                        if byte == b'\\' {
                            apc.finish(b"\x1b\\");
                            self.finish_apc(apc);
                            state = TerminalInputState::Ground;
                            break;
                        }
                        apc.append_payload(&[0x1b]);
                    }
                    match byte {
                        0x1b => apc.escape_pending = true,
                        0x9c => {
                            apc.finish(&[0x9c]);
                            self.finish_apc(apc);
                            state = TerminalInputState::Ground;
                            break;
                        }
                        _ => apc.append_payload(&[byte]),
                    }
                },
                TerminalInputState::Dcs(mut dcs) => loop {
                    if index >= bytes.len() {
                        state = TerminalInputState::Dcs(dcs);
                        break;
                    }
                    let byte = bytes[index];
                    index += 1;
                    if dcs.escape_pending {
                        dcs.escape_pending = false;
                        if byte == b'\\' {
                            dcs.finish(b"\x1b\\");
                            self.finish_dcs(dcs);
                            state = TerminalInputState::Ground;
                            break;
                        }
                        dcs.append_payload(&[0x1b]);
                    }
                    match byte {
                        0x1b => dcs.escape_pending = true,
                        0x9c => {
                            dcs.finish(&[0x9c]);
                            self.finish_dcs(dcs);
                            state = TerminalInputState::Ground;
                            break;
                        }
                        _ => dcs.append_payload(&[byte]),
                    }
                },
            }
        }
        self.input_state = state;
    }

    pub fn resize(&mut self, size: TerminalSize) -> Result<(), TerminalConfigError> {
        TerminalSize::new(size.cols, size.rows)?;
        self.term.resize(TerminalDimensions::new(
            usize::from(size.cols),
            usize::from(size.rows),
        ));
        self.size = size;
        Ok(())
    }

    pub fn scroll_display(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_page_up(&mut self) {
        self.term.scroll_display(Scroll::PageUp);
    }

    pub fn scroll_page_down(&mut self) {
        self.term.scroll_display(Scroll::PageDown);
    }

    pub fn scroll_to_top(&mut self) {
        self.term.scroll_display(Scroll::Top);
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    pub fn search(&self, query: &str, case_insensitive: bool) -> Vec<TerminalSearchMatch> {
        if query.is_empty() {
            return Vec::new();
        }
        let query = if case_insensitive {
            query
                .chars()
                .flat_map(char::to_lowercase)
                .collect::<String>()
        } else {
            query.to_owned()
        };
        let grid = self.term.grid();
        let columns = grid.columns();
        let mut matches = Vec::new();
        for line in grid.topmost_line().0..=grid.bottommost_line().0 {
            let row = &grid[Line(line)];
            let mut text = String::new();
            let mut column_map = Vec::new();
            let mut width_map = Vec::new();
            for column in 0..columns {
                let cell = &row[Column(column)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                let width = usize::from(cell.flags.contains(Flags::WIDE_CHAR)) + 1;
                if case_insensitive {
                    for character in cell.c.to_lowercase() {
                        text.push(character);
                        column_map.push(column);
                        width_map.push(width);
                    }
                } else {
                    text.push(cell.c);
                    column_map.push(column);
                    width_map.push(width);
                }
            }
            let mut search_from = 0;
            while let Some(offset) = text[search_from..].find(&query) {
                let byte_start = search_from + offset;
                let char_start = text[..byte_start].chars().count();
                let char_end = char_start + query.chars().count();
                let Some(column) = column_map.get(char_start).copied() else {
                    break;
                };
                let width = width_map[char_start..char_end].iter().sum();
                matches.push(TerminalSearchMatch {
                    line,
                    column,
                    width,
                });
                if matches.len() == MAX_SEARCH_MATCHES {
                    return matches;
                }
                search_from = byte_start + query.len().max(1);
                if search_from >= text.len() {
                    break;
                }
            }
        }
        matches
    }

    pub fn scroll_to_line(&mut self, line: i32) -> bool {
        let history = self.term.grid().history_size() as i32;
        let rows = i32::from(self.size.rows);
        if line < -history || line >= rows {
            return false;
        }
        let current = self.term.grid().display_offset() as i32;
        let desired = if line >= 0 {
            0
        } else {
            (-line + 2).clamp(0, history)
        };
        if desired != current {
            self.term.scroll_display(Scroll::Delta(desired - current));
        }
        true
    }

    pub fn drain_events(&self) -> Vec<EmulatorEvent> {
        self.listener.drain()
    }

    pub fn cwd(&self) -> Option<&str> {
        self.integration.cwd()
    }

    pub fn recent_cwds(&self) -> &[String] {
        self.integration.recent_cwds()
    }

    pub fn command_blocks(&self) -> &[CommandBlock] {
        self.integration.command_blocks()
    }

    pub fn active_command_block(&self) -> Option<CommandBlock> {
        self.integration.active_command_block(self.cursor_point())
    }

    pub fn latest_command_block(&self) -> Option<&CommandBlock> {
        self.integration.command_blocks().last()
    }

    pub fn latest_command_block_output(&self) -> Option<String> {
        self.latest_command_block()
            .map(|block| block.output.clone())
    }

    pub fn command_block_output(&self, block_index: usize) -> Option<String> {
        self.integration
            .command_blocks()
            .get(block_index)
            .map(|block| block.output.clone())
    }

    pub fn command_history(&self) -> Vec<CommandHistoryEntry> {
        self.integration.command_history()
    }

    pub fn replay_summary(&self) -> CommandReplaySummary {
        self.integration.replay_summary()
    }

    pub fn set_sensitive_prompt(&mut self, active: bool) {
        self.integration.set_history_paused(active);
    }

    pub fn history_paused(&self) -> bool {
        self.integration.history_paused()
    }

    pub fn snapshot(&self) -> TerminalSnapshot {
        let grid = self.term.grid();
        let rows = grid.screen_lines();
        let cols = grid.columns();
        let display_offset = grid.display_offset();
        let mut cells = vec![TerminalCell::default(); rows * cols];
        for indexed in grid.display_iter() {
            let row = indexed.point.line.0 + i32::try_from(display_offset).unwrap_or(i32::MAX);
            let column = indexed.point.column.0;
            if row >= 0 && usize::try_from(row).is_ok_and(|row| row < rows) && column < cols {
                cells[usize::try_from(row).unwrap_or(0) * cols + column] =
                    TerminalCell::from_cell(indexed.cell);
            }
        }
        let mode = *self.term.mode();
        let cursor = grid.cursor.point;
        TerminalSnapshot {
            size: self.size,
            cells,
            cursor: TerminalCursor {
                line: cursor.line.0,
                column: cursor.column.0,
                visible: mode.contains(TermMode::SHOW_CURSOR),
                shape: self.term.cursor_style().shape,
            },
            display_offset,
            alternate_screen: mode.contains(TermMode::ALT_SCREEN),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            application_cursor: mode.contains(TermMode::APP_CURSOR),
            cwd: self.integration.cwd().map(str::to_owned),
            recent_cwds: self.integration.recent_cwds().to_vec(),
            command_blocks: self.integration.command_blocks().to_vec(),
            active_command_block: self.active_command_block(),
            images: self.images.clone(),
        }
    }

    pub fn size(&self) -> TerminalSize {
        self.size
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integration::{CommandBlockStatus, TerminalRange};
    use alacritty_terminal::vte::ansi::NamedColor;

    fn line_text(snapshot: &TerminalSnapshot, row: usize) -> String {
        (0..usize::from(snapshot.size.cols))
            .filter_map(|column| snapshot.cell(row, column))
            .filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER))
            .map(|cell| cell.character)
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    #[test]
    fn feeds_text_cursor_ansi_styles_and_events() {
        let mut terminal = TerminalEmulator::new(TerminalConfig::default()).unwrap();
        terminal.feed(b"\x1b]2;Build console\x07\x1b[31;1mred\x1b[0m\r\nhello");
        let snapshot = terminal.snapshot();
        assert_eq!(line_text(&snapshot, 0), "red");
        assert_eq!(line_text(&snapshot, 1), "hello");
        let red = snapshot.cell(0, 0).unwrap();
        assert_eq!(red.foreground, Color::Named(NamedColor::Red));
        assert!(red.flags.contains(Flags::BOLD));
        assert_eq!(snapshot.cursor.line, 1);
        assert_eq!(snapshot.cursor.column, 5);
        assert!(snapshot.cursor.visible);
        assert!(
            terminal
                .drain_events()
                .iter()
                .any(|event| event == &EmulatorEvent::Title("Build console".to_owned()))
        );
    }

    #[test]
    fn resize_alternate_screen_and_scrollback_update_snapshots() {
        let mut terminal = TerminalEmulator::new(TerminalConfig {
            size: TerminalSize::new(20, 3).unwrap(),
            scrollback: 20,
        })
        .unwrap();
        for index in 0..8 {
            terminal.feed(format!("line-{index}\r\n").as_bytes());
        }
        terminal.scroll_display(2);
        let scrolled = terminal.snapshot();
        assert!(scrolled.display_offset > 0);
        assert!(line_text(&scrolled, 0).starts_with("line-"));
        let scrolled_offset = scrolled.display_offset;

        terminal.scroll_page_down();
        assert!(terminal.snapshot().display_offset < scrolled_offset);
        terminal.scroll_to_top();
        assert_eq!(terminal.snapshot().display_offset, 6);
        terminal.scroll_to_bottom();
        assert_eq!(terminal.snapshot().display_offset, 0);

        terminal.feed(b"\x1b[?1049h\x1b[2J\x1b[Halt");
        let alternate = terminal.snapshot();
        assert!(alternate.alternate_screen);
        assert_eq!(line_text(&alternate, 0), "alt");

        terminal.feed(b"\x1b[?1049l");
        terminal.resize(TerminalSize::new(30, 4).unwrap()).unwrap();
        let restored = terminal.snapshot();
        assert!(!restored.alternate_screen);
        assert_eq!(restored.size, TerminalSize { cols: 30, rows: 4 });
        assert_eq!(restored.cells.len(), 120);
    }

    #[test]
    fn handles_cjk_and_bracketed_paste_flags() {
        let mut terminal = TerminalEmulator::new(TerminalConfig::default()).unwrap();
        terminal.feed("\x1b[?2004h你好".as_bytes());
        let snapshot = terminal.snapshot();
        let first = snapshot.cell(0, 0).unwrap();
        assert_eq!(first.character, '你');
        assert!(first.flags.contains(Flags::WIDE_CHAR));
        assert!(
            snapshot
                .cell(0, 1)
                .unwrap()
                .flags
                .contains(Flags::WIDE_CHAR_SPACER)
        );
        assert_eq!(snapshot.cell(0, 2).unwrap().character, '好');
        assert!(snapshot.bracketed_paste);
    }

    #[test]
    fn searches_scrollback_case_insensitively_and_scrolls_to_match() {
        let mut terminal = TerminalEmulator::new(TerminalConfig {
            size: TerminalSize::new(40, 6).expect("terminal size"),
            scrollback: 200,
        })
        .expect("terminal");
        for index in 0..50 {
            let line = if index == 12 {
                format!("line-{index} NEEDLE value\r\n")
            } else {
                format!("line-{index}\r\n")
            };
            terminal.feed(line.as_bytes());
        }

        let matches = terminal.search("needle", true);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].column, 8);
        assert_eq!(matches[0].width, 6);
        assert!(terminal.scroll_to_line(matches[0].line));
        let snapshot = terminal.snapshot();
        assert!(
            (0..6).any(|row| line_text(&snapshot, row).contains("NEEDLE")),
            "match should be visible after scrolling"
        );
        assert!(terminal.search("missing", true).is_empty());
        assert!(terminal.search("", false).is_empty());
    }

    #[test]
    fn tracks_split_osc7_cwd_and_command_blocks_in_snapshot() {
        let mut terminal = TerminalEmulator::new(TerminalConfig::default()).unwrap();
        terminal.feed(b"\x1b]2;Build");
        terminal.feed(b" title\x07\x1b]7;file://host/home/");
        terminal.feed(b"ops\x1b\\$ \x1b]133;A\x07\x1b]133;B\x1b\\echo hello\r\n");
        terminal.feed(b"\x1b]133;C\x07hello\r\n\x1b]133;D;0\x07");

        let snapshot = terminal.snapshot();
        assert_eq!(snapshot.cwd.as_deref(), Some("/home/ops"));
        assert_eq!(snapshot.recent_cwds, vec!["/home/ops".to_owned()]);
        assert_eq!(snapshot.command_blocks.len(), 1);
        let block = &snapshot.command_blocks[0];
        assert_eq!(block.command, "echo hello");
        assert_eq!(block.output, "hello");
        assert_eq!(block.cwd.as_deref(), Some("/home/ops"));
        assert_eq!(block.exit_code, Some(0));
        assert_eq!(block.status, CommandBlockStatus::Succeeded);
        assert_eq!(
            block.output_range,
            TerminalRange {
                start: TerminalPoint { line: 1, column: 0 },
                end: TerminalPoint { line: 2, column: 0 },
            }
        );
        assert!(snapshot.active_command_block.is_none());
        assert_eq!(
            terminal.latest_command_block_output().as_deref(),
            Some("hello")
        );
        assert_eq!(terminal.command_block_output(0).as_deref(), Some("hello"));
        assert_eq!(terminal.command_history().len(), 1);
        let summary = terminal.replay_summary();
        assert_eq!(summary.total_blocks, 1);
        assert_eq!(summary.succeeded, 1);
        assert_eq!(summary.current_cwd.as_deref(), Some("/home/ops"));
        assert!(
            terminal
                .drain_events()
                .iter()
                .any(|event| event == &EmulatorEvent::Title("Build title".to_owned()))
        );
        assert!(line_text(&snapshot, 0).contains("$ echo hello"));
        assert!(line_text(&snapshot, 1).contains("hello"));
    }

    #[test]
    fn active_command_blocks_and_sensitive_pause_are_visible() {
        let mut terminal = TerminalEmulator::new(TerminalConfig::default()).unwrap();
        terminal.feed(b"\x1b]7;file://host/srv/app\x07\x1b]133;A\x07\x1b]133;B\x07");
        terminal.feed(b"tail -f app.log\r\n\x1b]133;C\x07partial");
        let snapshot = terminal.snapshot();
        let active = snapshot.active_command_block.expect("active block");
        assert_eq!(active.command, "tail -f app.log");
        assert_eq!(active.output, "partial");
        assert_eq!(active.status, CommandBlockStatus::Running);
        assert!(active.ended_at_ms.is_none());
        assert!(terminal.command_blocks().is_empty());

        terminal.set_sensitive_prompt(true);
        assert!(terminal.history_paused());
        assert!(terminal.snapshot().active_command_block.is_none());
        terminal.feed(
            b"\x1b]7;file://host/tmp\x07\x1b]133;A\x07\x1b]133;B\x07secret\r\n\x1b]133;C\x07hidden\x1b]133;D;0\x07",
        );
        assert!(terminal.command_blocks().is_empty());
        assert_eq!(terminal.cwd(), Some("/tmp"));

        terminal.set_sensitive_prompt(false);
        assert!(!terminal.history_paused());
        terminal.feed(
            b"\x1b]633;A\x07\x1b]633;B\x07\x1b]633;E;echo explicit\x07\x1b]633;C\x07ok\r\n\x1b]633;D;exit=0\x07",
        );
        assert_eq!(terminal.command_blocks().len(), 1);
        assert_eq!(terminal.command_blocks()[0].command, "echo explicit");
        assert_eq!(terminal.command_blocks()[0].output, "ok");
    }

    #[test]
    fn rejects_malicious_or_oversized_osc_without_swallowing_following_text() {
        let mut terminal = TerminalEmulator::new(TerminalConfig::default()).unwrap();
        terminal.feed(b"\x1b]7;file://host/%2e%2e/etc\x07safe");
        let snapshot = terminal.snapshot();
        assert!(snapshot.cwd.is_none());
        assert!(line_text(&snapshot, 0).contains("safe"));

        let mut oversized = Vec::new();
        oversized.extend_from_slice(b"\x1b]7;file://host/");
        oversized.extend(std::iter::repeat_n(b'a', MAX_OSC_BYTES + 64));
        oversized.push(0x07);
        oversized.extend_from_slice(b"after");
        terminal.feed(&oversized);
        let snapshot = terminal.snapshot();
        assert!(snapshot.cwd.is_none());
        assert!(line_text(&snapshot, 0).contains("safeafter"));

        terminal
            .feed(b"\x1b]133;A\x07\x1b]133;B\x07echo ok\r\n\x1b]133;C\x07ok\r\n\x1b]133;D;0\x07");
        assert_eq!(
            terminal.latest_command_block_output().as_deref(),
            Some("ok")
        );
        assert_eq!(terminal.search("after", false).len(), 1);
    }

    #[test]
    fn inline_image_protocols_feed_across_boundaries_and_populate_snapshots() {
        use crate::images::TerminalImageProtocol;
        use base64::Engine as _;

        let one_pixel_png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let iterm = format!("\x1b]1337;File=inline=1;width=3;height=2:{one_pixel_png}\x1b\\");
        let split = iterm.len() / 2;
        let mut terminal = TerminalEmulator::new(TerminalConfig {
            size: TerminalSize::new(40, 6).unwrap(),
            scrollback: 100,
        })
        .unwrap();
        terminal.feed(&iterm.as_bytes()[..split]);
        assert!(terminal.snapshot().images.is_empty());
        terminal.feed(&iterm.as_bytes()[split..]);
        let snapshot = terminal.snapshot();
        assert_eq!(snapshot.images.len(), 1);
        assert_eq!(snapshot.images[0].protocol, TerminalImageProtocol::Iterm2);
        assert_eq!(snapshot.images[0].display_columns, Some(3));
        assert_eq!(snapshot.images[0].display_rows, Some(2));

        terminal.feed(b"ab");
        let encoded = base64::engine::general_purpose::STANDARD.encode([255, 128, 0, 255]);
        let kitty = format!("\x1b_Gf=32,s=1,v=1,a=T,c=2,r=1;{encoded}\x1b\\");
        terminal.feed(kitty.as_bytes());
        let snapshot = terminal.snapshot();
        assert_eq!(snapshot.images.len(), 2);
        assert_eq!(snapshot.images[1].protocol, TerminalImageProtocol::Kitty);
        assert_eq!(snapshot.images[1].anchor.column, 2);
        assert_eq!(snapshot.images[1].display_columns, Some(2));

        terminal.feed(b"\x1bPq\"1;1;1;6#1;2;100;0;0#1~\x1b\\");
        let snapshot = terminal.snapshot();
        assert_eq!(snapshot.images.len(), 3);
        assert_eq!(snapshot.images[2].protocol, TerminalImageProtocol::Sixel);
        assert_eq!(
            (
                snapshot.images[2].pixel_width,
                snapshot.images[2].pixel_height
            ),
            (1, 6)
        );
    }

    #[test]
    fn kitty_delete_and_invalid_image_payloads_do_not_swallow_following_text() {
        let mut terminal = TerminalEmulator::new(TerminalConfig::default()).unwrap();
        terminal
            .feed(b"\x1b_Gf=32,s=1,v=1,a=T,i=7,p=3;/////w==\x1b\\after\x1b_Ga=d,i=7,p=3\x1b\\tail");
        let snapshot = terminal.snapshot();
        assert!(snapshot.images.is_empty());
        assert!(line_text(&snapshot, 0).contains("aftertail"));

        terminal.feed(b"\x1b_Gf=100,a=T;!!!!\x1b\\safe");
        let snapshot = terminal.snapshot();
        assert!(snapshot.images.is_empty());
        assert!(line_text(&snapshot, 0).contains("safe"));

        terminal.feed(b"\x1b]1337;File=inline=0:AAAA\x1b\\visible");
        let snapshot = terminal.snapshot();
        assert_eq!(snapshot.images.len(), 0);
        assert!(line_text(&snapshot, 0).contains("visible"));
    }
}

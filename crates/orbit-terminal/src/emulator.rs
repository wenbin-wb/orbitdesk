use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, Processor};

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
}

impl TerminalSnapshot {
    pub fn cell(&self, row: usize, column: usize) -> Option<&TerminalCell> {
        if row >= usize::from(self.size.rows) || column >= usize::from(self.size.cols) {
            return None;
        }
        self.cells.get(row * usize::from(self.size.cols) + column)
    }
}

pub struct TerminalEmulator {
    term: Term<Listener>,
    processor: Processor,
    listener: Listener,
    size: TerminalSize,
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
        })
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.processor.advance(&mut self.term, bytes);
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

    pub fn drain_events(&self) -> Vec<EmulatorEvent> {
        self.listener.drain()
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
        }
    }

    pub fn size(&self) -> TerminalSize {
        self.size
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}

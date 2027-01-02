mod cast;
mod emulator;
mod images;
mod integration;
mod triggers;

pub use alacritty_terminal::term::cell::Flags as CellFlags;
pub use alacritty_terminal::vte::ansi::{
    Color as TerminalColor, CursorShape, NamedColor as TerminalNamedColor,
};
pub use cast::{
    AsciicastError, AsciicastEvent, AsciicastEventKind, AsciicastPlayer, AsciicastRecording,
    parse_asciicast,
};
pub use emulator::{
    EmulatorEvent, TerminalCell, TerminalConfig, TerminalConfigError, TerminalCursor,
    TerminalEmulator, TerminalSearchMatch, TerminalSize, TerminalSnapshot,
};
pub use images::{TerminalImage, TerminalImageFormat, TerminalImageProtocol};
pub use integration::{
    CommandBlock, CommandBlockStatus, CommandHistoryEntry, CommandReplaySummary, TerminalPoint,
    TerminalRange,
};
pub use triggers::{
    MAX_TRIGGER_ACTIONS, MAX_TRIGGER_CAPTURE_GROUPS, MAX_TRIGGER_DELAY_MS,
    MAX_TRIGGER_EVENT_TEXT_BYTES, MAX_TRIGGER_EVENTS_PER_BATCH, MAX_TRIGGER_MATCH_OUTPUT_BYTES,
    MAX_TRIGGER_MATCHES_PER_LINE, MAX_TRIGGER_PATTERN_BYTES, MAX_TRIGGER_PENDING_EVENTS,
    MAX_TRIGGER_REGEX_NEST_LIMIT, MAX_TRIGGER_REGEX_SIZE, MAX_TRIGGER_RULE_ID_BYTES,
    MAX_TRIGGER_RULE_NAME_BYTES, MAX_TRIGGER_RULES, MAX_TRIGGER_SCOPE_PATTERN_BYTES,
    MAX_TRIGGER_SCOPE_PATTERNS, MAX_TRIGGER_SESSIONS, MAX_TRIGGER_TEMPLATE_BYTES,
    OutputTriggerAction, OutputTriggerContext, OutputTriggerEngine, OutputTriggerError,
    OutputTriggerEvent, OutputTriggerRange, OutputTriggerRule, OutputTriggerScope,
    OutputTriggerSpan, expand_capture_template, export_rules_json, import_rules_json,
    validate_trigger_rules,
};

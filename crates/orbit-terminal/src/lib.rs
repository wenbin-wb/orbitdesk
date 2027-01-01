mod emulator;

pub use alacritty_terminal::term::cell::Flags as CellFlags;
pub use alacritty_terminal::vte::ansi::{
    Color as TerminalColor, CursorShape, NamedColor as TerminalNamedColor,
};
pub use emulator::{
    EmulatorEvent, TerminalCell, TerminalConfig, TerminalConfigError, TerminalCursor,
    TerminalEmulator, TerminalSearchMatch, TerminalSize, TerminalSnapshot,
};

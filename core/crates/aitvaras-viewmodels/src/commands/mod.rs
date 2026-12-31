//! Suggested commands the user runs in a terminal (D39).

pub(crate) mod keys;
pub(crate) mod offer;
pub(crate) mod output;
pub(crate) mod runs;
pub(crate) mod screen;
mod send;
pub(crate) mod shell;

pub use keys::{TerminalInput, TerminalKey};
pub use output::{
    TerminalColor, TerminalCursor, TerminalLine, TerminalPatch, TerminalSpan, TerminalStyle,
};
pub(crate) use screen::folder_name;
pub use screen::{CommandRow, CommandState, CommandsListener, TerminalListener};

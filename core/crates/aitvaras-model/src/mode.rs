//! Modes (D14): one list for the whole app, chats and MCP tools alike. The
//! mode is the user's choice of how much runs without asking; the policy
//! applies it to each call's risk level.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    /// Reads run; every change asks unless a grant covers it.
    Ask,
    /// Reads and changes run; only critical calls (`confirmable`) ask.
    Auto,
    /// Nothing asks. Every call is still logged, and proposals and hard
    /// rules still apply.
    FullAccess,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Ask, Mode::Auto, Mode::FullAccess];

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Ask => "ask",
            Mode::Auto => "auto",
            Mode::FullAccess => "fullAccess",
        }
    }

    /// The mode [`Mode::as_str`] wrote.
    pub fn parse(text: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|mode| mode.as_str() == text)
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

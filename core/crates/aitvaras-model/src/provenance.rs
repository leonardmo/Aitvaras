//! Provenance (D14): every non-read action records which chat, agent, input,
//! device and trigger caused it.

use serde::{Deserialize, Serialize};

use crate::id::ChatId;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provenance {
    pub chat: Option<ChatId>,
    /// The agent that asked, such as `claude` or `codex`.
    pub agent: Option<String>,
    /// A short reference to the input that led here (message or event ID).
    pub input: Option<String>,
    /// The device that executed the action, as hex. Filled in by the
    /// executing peer, never trusted from the caller.
    pub device: Option<String>,
    pub trigger: Trigger,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Trigger {
    /// The user did it directly in the UI.
    #[default]
    User,
    /// An agent's tool call during a turn.
    Agent,
    /// A schedule or wake-up.
    Schedule,
    /// An app or device event.
    Event,
}

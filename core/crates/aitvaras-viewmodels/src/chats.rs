//! Every chat on this device, newest activity first. The sidebar groups
//! them by project and decides how many to show (chat.md, "Sidebar").

use std::sync::Arc;

use aitvaras_chat::{agent_title, parse_agent};
use aitvaras_model::Mode;
use aitvaras_store::chats::{self, ChatRecord, ChatStatus};
use aitvaras_store::{Change, Store, StoreError};
use serde::{Deserialize, Serialize};

use crate::diff::{Edit, keyed_diff};
use crate::subscription::Screen;

/// One state per look (chat.md, "One color and one shape per state").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ChatState {
    /// A turn is running.
    Running,
    /// The agent waits for an answer (approval, plan, questions).
    NeedsYou,
    /// The last turn finished and the user hasn't looked yet.
    Finished,
    Failed,
    Stopped,
    /// Frozen while it moves to another device.
    Moving,
    /// Nothing new.
    Seen,
}

impl ChatState {
    pub(crate) fn new(status: ChatStatus, unseen: bool) -> Self {
        match status {
            ChatStatus::Running => ChatState::Running,
            ChatStatus::NeedsYou => ChatState::NeedsYou,
            ChatStatus::Failed => ChatState::Failed,
            ChatStatus::Stopped => ChatState::Stopped,
            ChatStatus::Moving => ChatState::Moving,
            ChatStatus::Idle if unseen => ChatState::Finished,
            ChatStatus::Idle => ChatState::Seen,
        }
    }
}

/// Which agent runs a chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ChatAgent {
    ClaudeCode,
    Codex,
}

impl ChatAgent {
    pub(crate) fn kind(self) -> aitvaras_agents::AgentKind {
        match self {
            ChatAgent::ClaudeCode => aitvaras_agents::AgentKind::Claude,
            ChatAgent::Codex => aitvaras_agents::AgentKind::Codex,
        }
    }
}

/// How much a chat's agent may do without asking (D14). Applies from the
/// next turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ChatMode {
    Ask,
    Auto,
    FullAccess,
}

impl From<Mode> for ChatMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Ask => ChatMode::Ask,
            Mode::Auto => ChatMode::Auto,
            Mode::FullAccess => ChatMode::FullAccess,
        }
    }
}

impl From<ChatMode> for Mode {
    fn from(mode: ChatMode) -> Self {
        match mode {
            ChatMode::Ask => Mode::Ask,
            ChatMode::Auto => Mode::Auto,
            ChatMode::FullAccess => Mode::FullAccess,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ChatSummary {
    pub id: String,
    pub project_id: String,
    pub title: String,
    /// The agent's name, such as "Claude Code".
    pub agent_title: String,
    pub state: ChatState,
    /// Bold title: something happened since the user last looked.
    pub unseen: bool,
    pub updated_ms: u64,
    pub mode: ChatMode,
    /// The agent runs inside Aitvaras's sandbox. False only in Full access
    /// in a chat the user started; the chat header says so (D31).
    pub sandboxed: bool,
}

impl From<&ChatRecord> for ChatSummary {
    fn from(record: &ChatRecord) -> Self {
        ChatSummary {
            id: record.id.to_string(),
            project_id: record.project.to_string(),
            title: record.title.clone(),
            agent_title: parse_agent(&record.agent).map_or_else(
                |_| record.agent.clone(),
                |kind| agent_title(kind).to_owned(),
            ),
            state: ChatState::new(record.status, record.unseen),
            unseen: record.unseen,
            updated_ms: record.updated_ms,
            mode: record.mode.into(),
            sandboxed: record.sandboxed(),
        }
    }
}

/// Applied in order, like [`crate::ProjectsPatch`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatsPatch {
    Reset { chats: Vec<ChatSummary> },
    Insert { index: u32, chat: ChatSummary },
    Remove { index: u32 },
    Update { index: u32, chat: ChatSummary },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait ChatsListener: Send + Sync {
    fn on_patches(&self, patches: Vec<ChatsPatch>);
}

pub(crate) struct ChatsScreen {
    pub(crate) listener: Arc<dyn ChatsListener>,
}

impl Screen for ChatsScreen {
    type Request = ();
    type State = Vec<ChatSummary>;
    type Patch = ChatsPatch;

    fn cares(&self, change: Change) -> bool {
        change == Change::Chats
    }

    fn update(
        &mut self,
        store: &Store,
        _request: &(),
        previous: Option<&Vec<ChatSummary>>,
        _changes: &[Change],
    ) -> Result<(Vec<ChatSummary>, Vec<ChatsPatch>), StoreError> {
        let rows: Vec<ChatSummary> = store
            .read(chats::list)?
            .iter()
            .map(ChatSummary::from)
            .collect();
        let patches = match previous {
            None => vec![ChatsPatch::Reset {
                chats: rows.clone(),
            }],
            Some(previous) => keyed_diff(previous, &rows, |row| row.id.clone())
                .into_iter()
                .map(|edit| match edit {
                    Edit::Insert { index, item } => ChatsPatch::Insert {
                        index: index as u32,
                        chat: item,
                    },
                    Edit::Remove { index } => ChatsPatch::Remove {
                        index: index as u32,
                    },
                    Edit::Update { index, item } => ChatsPatch::Update {
                        index: index as u32,
                        chat: item,
                    },
                })
                .collect(),
        };
        Ok((rows, patches))
    }

    fn deliver(&self, patches: Vec<ChatsPatch>) {
        self.listener.on_patches(patches);
    }
}

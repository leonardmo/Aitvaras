//! Every chat on this device, newest activity first. The sidebar groups
//! them by project and decides how many to show (chat.md, "Sidebar").

use std::sync::Arc;

use aitvaras_chat::{agent_title, parse_agent};
use aitvaras_model::{Mode, ProjectId};
use aitvaras_store::chats::{self, ChatRecord, ChatStatus};
use aitvaras_store::mirrors;
use aitvaras_store::worktrees::{self, WorktreeRecord};
use aitvaras_store::{Change, Store, StoreError, drafts, servers, turns};
use serde::{Deserialize, Serialize};

use crate::diff::{Edit, keyed_diff};
use crate::mirrors::MirroredChat;
use crate::subscription::Screen;
use crate::transcript::AttachmentView;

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
    /// Local models. No app offers it yet (#511).
    Pi,
}

impl ChatAgent {
    pub(crate) fn of(kind: aitvaras_agents::AgentKind) -> Self {
        match kind {
            aitvaras_agents::AgentKind::Claude => ChatAgent::ClaudeCode,
            aitvaras_agents::AgentKind::Codex => ChatAgent::Codex,
            aitvaras_agents::AgentKind::Pi => ChatAgent::Pi,
        }
    }

    pub(crate) fn kind(self) -> aitvaras_agents::AgentKind {
        match self {
            ChatAgent::ClaudeCode => aitvaras_agents::AgentKind::Claude,
            ChatAgent::Codex => aitvaras_agents::AgentKind::Codex,
            ChatAgent::Pi => aitvaras_agents::AgentKind::Pi,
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

/// Whose message field a draft is in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(tag = "in", rename_all = "camelCase")]
pub enum DraftPlace {
    Chat {
        id: String,
    },
    /// A chat not started yet; `None` is General.
    NewChat {
        project: Option<String>,
    },
    /// A subchat of `parent` not started yet.
    NewSubchat {
        parent: String,
    },
}

impl From<drafts::Place> for DraftPlace {
    fn from(place: drafts::Place) -> Self {
        match place {
            drafts::Place::Chat(chat) => DraftPlace::Chat {
                id: chat.to_string(),
            },
            drafts::Place::NewChat(project) => DraftPlace::NewChat {
                project: (project != ProjectId::GENERAL).then(|| project.to_string()),
            },
            drafts::Place::NewSubchat(parent) => DraftPlace::NewSubchat {
                parent: parent.to_string(),
            },
        }
    }
}

/// A message the user hasn't sent yet, on this device (chat.md, "Drafts").
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ChatDraft {
    pub place: DraftPlace,
    pub text: String,
    /// Staged, ready to be sent.
    pub attachments: Vec<AttachmentView>,
    /// For a chat not started yet, once the user picked something.
    pub pick: Option<DraftPick>,
}

/// Where and on what the user wants a chat not started yet. It stays with
/// the text: what was written for a local model must not go to a cloud agent
/// because the app was closed in between (composer.md, "Local models").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct DraftPick {
    /// `None` follows the project's "New chats run on".
    pub device: Option<DraftDevice>,
    /// `None` follows the default.
    pub choice: Option<DraftChoice>,
    /// `None` starts in the usual mode. The apps never keep Full access: it
    /// is chosen again after the app was closed.
    pub mode: Option<ChatMode>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(tag = "on", rename_all = "camelCase")]
pub enum DraftDevice {
    ThisDevice,
    /// By its mesh ID.
    Paired {
        id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct DraftChoice {
    pub agent: ChatAgent,
    pub account: Option<String>,
    pub model: String,
    pub effort: String,
    /// The device it was picked for: each has its own models.
    pub made_for: DraftDevice,
}

/// Without what was typed: it never belongs in a log.
impl std::fmt::Debug for ChatDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatDraft")
            .field("place", &self.place)
            .field("attachments", &self.attachments.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ChatSummary {
    pub id: String,
    pub project_id: String,
    pub title: String,
    #[serde(default)]
    pub glyph: String,
    #[serde(default)]
    pub archived: bool,
    /// The agent's name, such as "Claude Code".
    pub agent_title: String,
    /// `None` from an older peer, or for an agent this version doesn't know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub agent: Option<ChatAgent>,
    /// The account, when it isn't the agent's first one (#344).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub account: Option<String>,
    pub state: ChatState,
    /// Bold title: something happened since the user last looked.
    pub unseen: bool,
    pub updated_ms: u64,
    pub mode: ChatMode,
    /// The agent runs inside Aitvaras's sandbox now. False only in Full
    /// access in a chat the user started, and until the end of a turn that
    /// began in it; the chat header says so (D31).
    pub sandboxed: bool,
    /// Where the next turn runs, when that differs from the running one:
    /// the sandbox changes only between turns (D14).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub sandbox_next: Option<bool>,
    /// The chat this one continues (Continue from mirror, D11).
    #[serde(default)]
    pub continued_from: Option<ChatLink>,
    /// Chats that continue this one, here or on other devices.
    #[serde(default)]
    pub continued_as: Vec<ChatLink>,
    /// The chat's own worktree, when it has one. Absent on older peers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<ChatWorktree>,
    /// "Keep this Mac awake until it continues" holds for this chat; the
    /// sidebar shows it, and the app holds a power assertion while any
    /// chat has it. An older peer sends none.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub keep_awake: bool,
    /// The model the chat runs with; empty: the CLI's own default (#282).
    /// An older peer sends none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub model: String,
    /// The effort; empty: the model's default or none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub effort: String,
    /// When Full access ends (unix ms), in a chat in Full access with a
    /// time limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub full_access_ends_ms: Option<u64>,
    /// The chat is in Full access until the user turns it off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub full_access_open: bool,
    /// On a local model in Full access: the user may let the agent leave the
    /// sandbox, or bring it back, between two turns (D31). Never in a chat
    /// they didn't start. An older peer sends none and offers neither.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub may_leave_sandbox: bool,
    /// Only local models may read the chat (local-models.md, "Restricted
    /// chats"), until the user lifts that. An older peer sends none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub restricted: bool,
    /// A configuration proposal waits for the user, whatever the chat's
    /// turn does. An older peer sends none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub proposal_waits: bool,
    /// The running turn doesn't get on (chat.md, "Is it really working?").
    /// An older peer sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub stuck: Option<crate::StuckKind>,
    /// The chat this one is a subchat of (#595). An older peer sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub parent: Option<String>,
    /// The highest mode a subchat can have now: its parent's. `None` in any
    /// other chat and in a copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub mode_limit: Option<ChatMode>,
    /// The chat follows a kind of model ("the newest Opus") and its CLI
    /// names a newer one so now: the composer offers "Switch to" and
    /// "Keep" (#637). An older peer sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub newer_model: Option<NewerModel>,
    /// The user's servers the chat may work on until they end it (D42). An
    /// older peer sends none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub servers: Vec<ChatServer>,
}

/// A server a chat may work on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ChatServer {
    pub name: String,
    /// It may change things there, or only look.
    pub changes: bool,
    /// The agents' own key signs in there, by the user's approval (D48).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub key: Option<ServerKeyView>,
}

/// The approval of the agents' key that a chat uses on a server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ServerKeyView {
    pub until_ms: u64,
    /// The device the user approved it on; empty when it has no name.
    pub approved_on: String,
}

/// The servers of `chat`, with the agents' key where it is used. In Full access
/// a chat can have that without a yes of its own.
fn chat_servers(
    conn: &rusqlite::Connection,
    me: &str,
    chat: aitvaras_model::ChatId,
    now_ms: u64,
) -> Result<Vec<ChatServer>, StoreError> {
    let areas = servers::list(conn, me, chat)?.into_iter();
    let mut rows: Vec<_> = areas
        .map(|area| ChatServer {
            name: area.server,
            changes: area.changes,
            key: None,
        })
        .collect();
    for (name, ends, by) in aitvaras_store::agent_keys::in_use(conn, chat, now_ms / 1000)? {
        let key = Some(ServerKeyView {
            until_ms: ends.saturating_mul(1000),
            approved_on: by,
        });
        match rows.iter_mut().find(|row| row.name == name) {
            Some(row) => row.key = key,
            None => rows.push(ChatServer {
                name,
                changes: true,
                key,
            }),
        }
    }
    Ok(rows)
}

/// The most servers kept of another device's chat.
const MAX_SERVERS: usize = 50;

/// Whether another device's name for a server is one that names one: letters,
/// digits and a few signs.
fn is_plain(name: &str) -> bool {
    (1..=253).contains(&name.len())
        && (name.bytes()).all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// The newer model a chat could switch to (#637).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct NewerModel {
    /// What `set_chat_model` takes.
    pub id: String,
    pub name: String,
}

/// The longest name of a model kept from another device.
const MAX_MODEL_NAME: usize = 80;

impl NewerModel {
    /// As another device sent it: a value a chat could pass to a CLI, and
    /// one plain line as its name. The owning device checks the model
    /// against its own list again when it is chosen.
    pub(crate) fn checked(self) -> Option<Self> {
        if self.id.len() > 128 || !aitvaras_agents::models::safe_value(&self.id) {
            return None;
        }
        let name = crate::remote::models::clean(&self.name, MAX_MODEL_NAME);
        Some(NewerModel {
            name: if name.is_empty() {
                self.id.clone()
            } else {
                name
            },
            id: self.id,
        })
    }
}

/// One model an agent CLI offers on this device (#282), for the Model chip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ChatModel {
    /// What the chat stores: a concrete model, never an alias.
    pub id: String,
    pub name: String,
    pub description: String,
    /// The effort levels it accepts, lowest first; empty: none.
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    /// The CLI's default model.
    pub is_default: bool,
    /// Listed under "More" (older or less common models).
    pub more: bool,
    /// The name its CLI offers it under as the newest of a kind (#637). A
    /// default model in the settings is kept as this name, so an app finds
    /// a setting's model by its id or by this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default = None))]
    pub kind: Option<String>,
}

impl From<aitvaras_agents::ModelInfo> for ChatModel {
    fn from(model: aitvaras_agents::ModelInfo) -> Self {
        ChatModel {
            kind: model.kind().map(str::to_owned),
            id: model.id,
            name: model.name,
            description: model.description,
            efforts: model.efforts,
            default_effort: model.default_effort,
            is_default: model.default,
            more: model.more,
        }
    }
}

/// A chat's worktree, as the chat header shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ChatWorktree {
    pub path: String,
    pub branch: String,
    /// The folder is gone: the chat offers "Recreate from branch".
    pub gone: bool,
}

impl From<&WorktreeRecord> for ChatWorktree {
    fn from(worktree: &WorktreeRecord) -> Self {
        ChatWorktree {
            path: worktree.path.clone(),
            branch: worktree.branch.clone(),
            gone: worktree.gone,
        }
    }
}

/// A link to another chat and the device that owns it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ChatLink {
    pub chat: String,
    /// The owner's device ID (hex); `None` for this device.
    pub device: Option<String>,
}

impl ChatSummary {
    /// Fills in the account's name and the links to and from other chats.
    pub(crate) fn with_links(mut self, conn: &rusqlite::Connection) -> Result<Self, StoreError> {
        let backend = match (&self.account, self.agent) {
            (Some(account), _) => aitvaras_chat::Backend::parse(account),
            (None, agent) => agent.map(|agent| agent.kind().into()),
        };
        if let Some(backend) = backend {
            self.agent_title = aitvaras_chat::backend_title(conn, &backend)?;
        }
        let Ok(id) = self.id.parse::<aitvaras_model::ChatId>() else {
            return Ok(self);
        };
        let from = match mirrors::own_links(conn, id)? {
            Some((_, from)) => from,
            None => mirrors::get(conn, id)?.and_then(|m| m.head.continued_from),
        };
        self.continued_from = from.map(|(chat, owner)| ChatLink {
            chat: chat.to_string(),
            device: Some(owner).filter(|o| !o.is_empty()),
        });
        self.continued_as = mirrors::continued_as(conn, id)?
            .into_iter()
            .map(|(chat, owner)| ChatLink {
                chat: chat.to_string(),
                device: owner,
            })
            .collect();
        Ok(self)
    }
}

/// An older version let agents give a chat the folder, which looks like a
/// project; it shows what fits its title instead.
fn chat_glyph(record: &ChatRecord) -> String {
    use aitvaras_tools::glyphs;
    if record.glyph == glyphs::FOLDER {
        return glyphs::matching(&record.title)
            .unwrap_or(glyphs::PLAIN)
            .to_owned();
    }
    record.glyph.clone()
}

impl From<&ChatRecord> for ChatSummary {
    fn from(record: &ChatRecord) -> Self {
        ChatSummary {
            id: record.id.to_string(),
            project_id: record.project.to_string(),
            title: record.title.clone(),
            glyph: chat_glyph(record),
            archived: record.archived,
            agent_title: parse_agent(&record.agent).map_or_else(
                |_| record.agent.clone(),
                |kind| agent_title(kind).to_owned(),
            ),
            agent: parse_agent(&record.agent).ok().map(ChatAgent::of),
            account: aitvaras_chat::Backend::parse(&record.agent)
                .filter(|backend| backend.account().is_some())
                .map(|backend| backend.name()),
            state: ChatState::new(record.status, record.unseen),
            unseen: record.unseen,
            updated_ms: record.updated_ms,
            mode: record.mode.into(),
            sandboxed: record.sandboxed(),
            sandbox_next: None,
            continued_from: None,
            continued_as: Vec::new(),
            worktree: None,
            keep_awake: false,
            model: record.model.clone(),
            effort: record.effort.clone(),
            full_access_ends_ms: (record.mode == aitvaras_model::Mode::FullAccess
                && !record.full_access_open)
                .then_some(record.full_access_until_ms)
                .flatten(),
            full_access_open: record.mode == aitvaras_model::Mode::FullAccess
                && record.full_access_open,
            may_leave_sandbox: record.may_leave_sandbox(),
            restricted: record.mark.restricted,
            proposal_waits: false,
            stuck: None,
            parent: record.parent.as_ref().map(|parent| parent.chat.to_string()),
            mode_limit: None,
            newer_model: None,
            servers: Vec::new(),
        }
    }
}

/// What tells whether a chat's CLI names a newer model than the chat's own
/// (#637): the kind each chat follows and each agent's list, read once per
/// update of a screen.
pub(crate) struct Newer {
    kinds: std::collections::HashMap<aitvaras_model::ChatId, String>,
    lists: std::collections::HashMap<String, Vec<aitvaras_agents::ModelInfo>>,
}

impl Newer {
    pub(crate) fn load(conn: &rusqlite::Connection) -> Result<Self, StoreError> {
        Ok(Newer {
            kinds: chats::followed(conn)?,
            lists: std::collections::HashMap::new(),
        })
    }

    pub(crate) fn of(
        &mut self,
        conn: &rusqlite::Connection,
        record: &ChatRecord,
    ) -> Result<Option<NewerModel>, StoreError> {
        let Some(kind) = self.kinds.get(&record.id) else {
            return Ok(None);
        };
        if !self.lists.contains_key(&record.agent) {
            let models = aitvaras_store::agent_models::get(conn, &record.agent)?
                .and_then(|stored| serde_json::from_str(&stored.models).ok())
                .unwrap_or_default();
            self.lists.insert(record.agent.clone(), models);
        }
        let models = self.lists.get(&record.agent).map_or(&[][..], Vec::as_slice);
        Ok(
            aitvaras_chat::newer_for(record, kind, models).map(|model| NewerModel {
                id: model.id.clone(),
                name: model.name.clone(),
            }),
        )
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

impl ChatsPatch {
    /// A patch another device sent, with what it offers checked
    /// ([`NewerModel::checked`]).
    pub(crate) fn received(self) -> Self {
        let checked = |mut chat: ChatSummary| {
            chat.newer_model = chat.newer_model.and_then(NewerModel::checked);
            chat.servers.retain(|server| is_plain(&server.name));
            chat.servers.truncate(MAX_SERVERS);
            chat
        };
        match self {
            ChatsPatch::Reset { chats } => ChatsPatch::Reset {
                chats: chats.into_iter().map(checked).collect(),
            },
            ChatsPatch::Insert { index, chat } => ChatsPatch::Insert {
                index,
                chat: checked(chat),
            },
            ChatsPatch::Update { index, chat } => ChatsPatch::Update {
                index,
                chat: checked(chat),
            },
            remove @ ChatsPatch::Remove { .. } => remove,
        }
    }
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait ChatsListener: Send + Sync {
    fn on_patches(&self, patches: Vec<ChatsPatch>);
}

pub(crate) struct ChatsScreen {
    pub(crate) service: Arc<aitvaras_chat::ChatService>,
    pub(crate) listener: Arc<dyn ChatsListener>,
}

fn patches(previous: Option<&Vec<ChatSummary>>, rows: &[ChatSummary]) -> Vec<ChatsPatch> {
    match previous {
        None => vec![ChatsPatch::Reset {
            chats: rows.to_vec(),
        }],
        Some(previous) => keyed_diff(previous, rows, |row| row.id.clone())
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
    }
}

/// One of this device's own chats as the list shows it. `record`: as it
/// counts now ([`ChatRecord::at`]).
pub(crate) fn summary(
    conn: &rusqlite::Connection,
    service: &aitvaras_chat::ChatService,
    record: &ChatRecord,
) -> Result<ChatSummary, StoreError> {
    let mut row = ChatSummary::from(record).with_links(conn)?;
    (row.sandboxed, row.sandbox_next) = service.sandbox(record);
    row.proposal_waits = aitvaras_store::proposals::needs_user(conn, record.id)?;
    row.mode_limit = record.parent.as_ref().map(|p| p.state.mode.into());
    if record.status == ChatStatus::Running {
        row.stuck = service.live(record.id).stuck.map(|stuck| stuck.kind.into());
    }
    Ok(row)
}

impl Screen for ChatsScreen {
    type Request = ();
    type State = Vec<ChatSummary>;
    type Patch = ChatsPatch;

    fn cares(&self, change: Change) -> bool {
        // An approved proposal waits until its server is set up or deleted.
        // A server the project always allows shows until that is removed.
        matches!(change, Change::Chats | Change::McpServers | Change::Grants)
    }

    fn update(
        &mut self,
        store: &Store,
        _request: &(),
        previous: Option<&Vec<ChatSummary>>,
        _changes: &[Change],
    ) -> Result<(Vec<ChatSummary>, Vec<ChatsPatch>), StoreError> {
        let (now, me) = (store.now_ms(), store.device_hex());
        let rows: Vec<ChatSummary> = store.read(|conn| {
            let worktrees: std::collections::HashMap<_, _> = worktrees::list(conn)?
                .into_iter()
                .map(|w| (w.chat, w))
                .collect();
            let awake = turns::keep_awake_chats(conn)?;
            let mut newer = Newer::load(conn)?;
            chats::list(conn)?
                .into_iter()
                .map(|record| {
                    let record = record.at(now);
                    let mut row = summary(conn, &self.service, &record)?;
                    row.worktree = worktrees.get(&record.id).map(ChatWorktree::from);
                    row.keep_awake = awake.contains(&record.id);
                    row.newer_model = newer.of(conn, &record)?;
                    row.servers = chat_servers(conn, &me, record.id, now)?;
                    Ok(row)
                })
                .collect()
        })?;
        let patches = patches(previous, &rows);
        Ok((rows, patches))
    }

    fn deliver(&self, patches: Vec<ChatsPatch>) {
        self.listener.on_patches(patches);
    }
}

/// Other devices' chats mirrored here (D11), most recently active first:
/// read-only, with their owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MirrorsPatch {
    Reset { chats: Vec<MirroredChat> },
    Insert { index: u32, chat: MirroredChat },
    Remove { index: u32 },
    Update { index: u32, chat: MirroredChat },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait MirrorsListener: Send + Sync {
    fn on_patches(&self, patches: Vec<MirrorsPatch>);
}

pub(crate) struct MirrorsScreen {
    pub(crate) listener: Arc<dyn MirrorsListener>,
}

impl Screen for MirrorsScreen {
    type Request = ();
    type State = Vec<MirroredChat>;
    type Patch = MirrorsPatch;

    fn cares(&self, change: Change) -> bool {
        change == Change::Chats
    }

    fn update(
        &mut self,
        store: &Store,
        _request: &(),
        previous: Option<&Vec<MirroredChat>>,
        _changes: &[Change],
    ) -> Result<(Vec<MirroredChat>, Vec<MirrorsPatch>), StoreError> {
        let rows: Vec<MirroredChat> = store.read(|conn| {
            let mut out = Vec::new();
            for mirror in mirrors::list(conn)? {
                // Already this device's own (a Move arrived): shown there.
                if mirrors::owns(conn, mirror.head.chat)? {
                    continue;
                }
                let chat = ChatSummary::from(&mirror.record()).with_links(conn)?;
                out.push(MirroredChat {
                    chat,
                    owner: mirror.head.owner.clone(),
                    owner_name: mirror.head.owner_name.clone(),
                    branch: mirror.head.branch.clone(),
                });
            }
            Ok(out)
        })?;
        let patches = match previous {
            None => vec![MirrorsPatch::Reset {
                chats: rows.clone(),
            }],
            Some(previous) => keyed_diff(previous, &rows, |row| row.chat.id.clone())
                .into_iter()
                .map(|edit| match edit {
                    Edit::Insert { index, item } => MirrorsPatch::Insert {
                        index: index as u32,
                        chat: item,
                    },
                    Edit::Remove { index } => MirrorsPatch::Remove {
                        index: index as u32,
                    },
                    Edit::Update { index, item } => MirrorsPatch::Update {
                        index: index as u32,
                        chat: item,
                    },
                })
                .collect(),
        };
        Ok((rows, patches))
    }

    fn deliver(&self, patches: Vec<MirrorsPatch>) {
        self.listener.on_patches(patches);
    }
}

#[cfg(test)]
mod newer_model_tests {
    use super::*;

    fn offer(id: &str, name: &str) -> Option<NewerModel> {
        NewerModel {
            id: id.into(),
            name: name.into(),
        }
        .checked()
    }

    /// What another device offers to switch to is its text (D19): only a
    /// value a CLI could take, under one short plain line.
    #[test]
    fn another_devices_offer_is_a_plain_model() {
        let kept = offer("big-2", "Big 2").unwrap();
        assert_eq!((kept.id.as_str(), kept.name.as_str()), ("big-2", "Big 2"));
        for id in ["", "--dangerously-skip", "a b", "a;b", &"m".repeat(129)] {
            assert_eq!(offer(id, "Model"), None, "{id:?}");
        }
        let long = offer("big-2", &format!("Big\n2\t\u{202e}{}", "x".repeat(500))).unwrap();
        assert!(!long.name.contains(['\n', '\t', '\u{202e}']));
        assert_eq!(long.name.chars().count(), 80);
        assert_eq!(offer("big-2", " \n ").unwrap().name, "big-2");
    }
}

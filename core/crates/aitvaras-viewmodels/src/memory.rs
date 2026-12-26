//! The Memory page and a chat's memory lines (D20;
//! docs/features/memory-and-knowledge.md, "What the user sees";
//! design/components/pages.md, "Memory").
//!
//! This is the user's own screen: it shows sensitive memories too, which
//! agents on cloud models never see. Every text it shows is read from the
//! store when the screen updates, so once a memory is erased its text is
//! gone from here as well, and a chat's line says "Erased".

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use aitvaras_agents::transcript::ToolState;
use aitvaras_model::{ChatId, MEMORY_TOOLS, ProjectId, is_memory_call};
use aitvaras_store::memory::{self, Actor, Entry, Memory, State, What};
use aitvaras_store::{Change, Store, StoreError, WriteCtx, chats, mirrors, ops};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;
use uuid::Uuid;

use crate::diff::{Edit, keyed_diff};
use crate::subscription::{Screen, Subscription};

/// One UI action with private inputs captured in the writer closure.
type WriteMemory<T> = Box<dyn FnOnce(&mut WriteCtx<'_>) -> Result<T, StoreError> + Send>;

struct UserMemoryWrite<T> {
    operation: Mutex<Option<WriteMemory<T>>>,
    store: Store,
    definition: aitvaras_model::ToolDefinition,
    result: Mutex<Option<Result<T, StoreError>>>,
}

impl<T> std::fmt::Debug for UserMemoryWrite<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("UserMemoryWrite")
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl<T: Send + 'static> aitvaras_model::Tool for UserMemoryWrite<T> {
    fn definition(&self) -> &aitvaras_model::ToolDefinition {
        &self.definition
    }

    fn describe(&self, _: &Value) -> String {
        self.definition.title.clone()
    }

    async fn run(&self, _: Value) -> Result<aitvaras_model::ToolOutput, aitvaras_model::ToolError> {
        use aitvaras_model::{ToolError, ToolOutput};
        let operation = self
            .operation
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
            .ok_or_else(|| ToolError::Failed("The memory action was already run.".into()))?;
        let result = self.store.write(operation).await;
        let outcome = if result.is_ok() {
            Ok(ToolOutput {
                summary: self.definition.title.clone(),
                detail: None,
            })
        } else {
            // The UI can show the typed error. Activity must never get memory content.
            Err(ToolError::Failed(
                "The memory action could not be completed.".into(),
            ))
        };
        if let Ok(mut slot) = self.result.lock() {
            *slot = Some(result);
        }
        outcome
    }
}

pub(crate) type ConfirmMemoryErase = Box<dyn FnOnce(aitvaras_model::CardId, String) + Send>;

pub(crate) async fn user_write<T: Send + 'static>(
    core: &crate::Core,
    name: &'static str,
    title: &'static str,
    memory: Option<Uuid>,
    operation: WriteMemory<T>,
    confirmation: Option<ConfirmMemoryErase>,
) -> Result<Option<T>, crate::CoreError> {
    use aitvaras_model::{InvocationId, Mode, Provenance, Risk, ToolDefinition, Trigger};
    use aitvaras_policy::{CallResult, ToolCall};

    let store = core.store().clone();
    let invocation = InvocationId::new(store.ids().as_ref());
    let confirms = confirmation.is_some();
    let tool = Arc::new(UserMemoryWrite {
        operation: Mutex::new(Some(operation)),
        store,
        definition: ToolDefinition {
            name: name.into(),
            title: title.into(),
            description: title.into(),
            risk: if confirms {
                Risk::Confirmable
            } else {
                Risk::ReversibleWrite
            },
            input_schema: serde_json::json!({"type": "object"}),
            annotations: None,
            always_asks: confirms,
        },
        result: Mutex::default(),
    });
    let outcome = core
        .engine()
        .invoke_tool_with_approval(
            invocation,
            tool.clone(),
            ToolCall {
                tool: name.into(),
                input: Value::Null,
                project: None,
                provenance: Provenance {
                    input: memory.map(|id| id.to_string()),
                    trigger: Trigger::User,
                    ..Provenance::default()
                },
                chat_mode: false,
                mode: Mode::Auto,
            },
            confirmation,
        )
        .await?;
    if let Some(result) = tool.result.lock().ok().and_then(|mut slot| slot.take()) {
        return result.map(Some).map_err(Into::into);
    }
    match outcome {
        CallResult::Denied { .. } | CallResult::Cancelled if confirms => Ok(None),
        result => Err(crate::CoreError::Invalid {
            message: result.message_for_agent(),
        }),
    }
}

pub(crate) async fn reversible_write<T: Send + 'static>(
    core: &crate::Core,
    name: &'static str,
    title: &'static str,
    memory: Option<Uuid>,
    operation: impl FnOnce(&mut WriteCtx<'_>) -> Result<T, StoreError> + Send + 'static,
) -> Result<T, crate::CoreError> {
    user_write(core, name, title, memory, Box::new(operation), None)
        .await?
        .ok_or_else(|| crate::CoreError::Invalid {
            message: "The memory action was cancelled.".into(),
        })
}

/// Changes listed under "Recent changes".
pub const RECENT_CHANGES: usize = 8;
/// Entries a memory's history shows.
pub const HISTORY: usize = 100;
const DAY_MS: u64 = 86_400_000;

/// Which memories the page shows by where they apply.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MemoryScopeFilter {
    /// General memories and every project's.
    #[default]
    All,
    /// Only the general ones.
    General,
    /// Only one project's.
    Project { project_id: String },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum MemoryStateFilter {
    /// Active memories, with Recent changes and Always known.
    #[default]
    InUse,
    Archived,
    Trash,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum MemoryKindFilter {
    #[default]
    All,
    AlwaysKnown,
    /// Sensitive memories: only local models see them.
    LocalModelsOnly,
}

/// What the page shows: its three filters and the search text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct MemoryFilter {
    pub scope: MemoryScopeFilter,
    pub state: MemoryStateFilter,
    pub kind: MemoryKindFilter,
    /// Keywords; empty shows everything the filters let through.
    pub search: String,
}

/// Who did something to a memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MemoryActorView {
    /// The user, on any of their devices.
    You,
    /// A chat's agent (`claude`, `codex`). `chat_title` is `None` when the
    /// chat is gone or not on this device.
    Agent {
        agent: String,
        chat_id: String,
        chat_title: Option<String>,
    },
    /// Aitvaras's own cleanup: the cap, a passed end date, a deleted
    /// project.
    Cleanup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MemoryStateView {
    Active,
    Archived,
    /// In the trash; erased on every device at `erase_at_ms`.
    Trashed {
        erase_at_ms: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct MemoryRow {
    pub id: String,
    pub title: String,
    pub text: String,
    /// `None` for a general memory ("Everywhere").
    pub project_id: Option<String>,
    /// The project's name; `None` for a general memory, or a project that
    /// was deleted or hasn't arrived from another device yet.
    pub project_name: Option<String>,
    /// Who saved it first.
    pub source: MemoryActorView,
    pub created_ms: u64,
    pub changed_ms: u64,
    pub used_ms: Option<u64>,
    /// When it goes to the trash by itself.
    pub end_ms: Option<u64>,
    pub state: MemoryStateView,
    pub always_known: bool,
    /// "Local models only".
    pub sensitive: bool,
}

/// What a change did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum MemoryChangeKind {
    Saved,
    Changed,
    Archived,
    Trashed,
    Restored,
    Undone,
    /// Made by a newer version.
    Other,
}

impl From<What> for MemoryChangeKind {
    fn from(what: What) -> Self {
        match what {
            What::Saved => MemoryChangeKind::Saved,
            What::Changed => MemoryChangeKind::Changed,
            What::Archived => MemoryChangeKind::Archived,
            What::Trashed => MemoryChangeKind::Trashed,
            What::Restored => MemoryChangeKind::Restored,
            What::Undone => MemoryChangeKind::Undone,
            What::Other => MemoryChangeKind::Other,
        }
    }
}

/// A field a change wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum MemoryField {
    /// The title or the text.
    Text,
    /// General or which project.
    Scope,
    AlwaysKnown,
    Sensitive,
    EndDate,
    State,
}

/// One entry of Recent changes or of a memory's history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct MemoryChangeRow {
    pub id: String,
    pub memory_id: String,
    pub kind: MemoryChangeKind,
    /// The memory's title now; `None` once it is erased.
    pub title: Option<String>,
    pub by: MemoryActorView,
    pub at_ms: u64,
    /// The fields it wrote, besides the state of a save, trash or restore.
    pub fields: Vec<MemoryField>,
    /// The text before a change of the text, for the history.
    pub text_before: Option<String>,
    /// Undo takes it back: it is the memory's latest change.
    pub can_undo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum MemorySection {
    RecentChanges,
    AlwaysKnown,
    /// Active memories that aren't always known.
    Memories,
    Archived,
    Trash,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MemoryPageItem {
    Change { change: MemoryChangeRow },
    Memory { memory: MemoryRow },
}

/// A row of the page, in order: its sections follow each other, and a
/// section's title goes above its first row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct MemoryPageRow {
    /// Stable identity: `change:<id>` or `memory:<id>`.
    pub key: String,
    pub section: MemorySection,
    pub item: MemoryPageItem,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MemoryPatch {
    Reset { rows: Vec<MemoryPageRow> },
    Insert { index: u32, row: MemoryPageRow },
    Remove { index: u32 },
    Update { index: u32, row: MemoryPageRow },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait MemoryListener: Send + Sync {
    fn on_patches(&self, patches: Vec<MemoryPatch>);
}

/// Where a memory the user adds or moves applies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MemoryScopeInput {
    General,
    Project { project_id: String },
}

/// A memory the user adds on the page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct NewMemoryInput {
    pub title: String,
    pub text: String,
    pub scope: MemoryScopeInput,
    pub always_known: bool,
    pub sensitive: bool,
}

/// What the user changes; `None` leaves a field as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct MemoryEditInput {
    pub title: Option<String>,
    pub text: Option<String>,
    pub scope: Option<MemoryScopeInput>,
    pub always_known: Option<bool>,
    pub sensitive: Option<bool>,
}

/// What a memory line in a chat says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum MemoryLineKind {
    Saved,
    Changed,
    Trashed,
    /// The agent looked memories up.
    Found,
}

/// A memory a line names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct MemoryRefView {
    pub id: String,
    /// Its title now; `None` once it is erased.
    pub title: Option<String>,
}

/// The change Undo on a line takes back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct MemoryUndoView {
    pub memory_id: String,
    pub change_id: String,
}

/// One replacement trashed as part of a save or update.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct MemoryReplacementView {
    pub memory: MemoryRefView,
    pub undo: Option<MemoryUndoView>,
    pub undone: bool,
}

/// A memory tool call in a chat, as one quiet line (transcript-and-cards.md,
/// "Memory"): Saved, Changed, Moved to trash with Undo, or Recalled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct MemoryLineView {
    pub kind: MemoryLineKind,
    /// The memory it is about; for `Found`, those found, in order.
    pub memories: Vec<MemoryRefView>,
    /// While the call's change is still the memory's latest.
    pub undo: Option<MemoryUndoView>,
    /// The call's change was taken back.
    pub undone: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default = false))]
    pub always_known: bool,
    /// The full result card after a policy approval. Read from live memory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub details: Option<Box<MemoryRow>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default = []))]
    pub replacements: Vec<MemoryReplacementView>,
}

// The page.

pub(crate) struct MemoryScreen {
    pub(crate) listener: Arc<dyn MemoryListener>,
}

/// A Memory page subscription whose filters can change.
#[derive(Debug)]
pub struct MemorySubscription {
    pub(crate) subscription: Subscription,
    pub(crate) filter: watch::Sender<MemoryFilter>,
}

impl MemorySubscription {
    /// Shows other memories: answered with the patches from the current
    /// rows to the new ones.
    pub fn set_filter(&self, filter: MemoryFilter) {
        self.filter.send_replace(filter);
    }

    pub async fn close(self) {
        self.subscription.close().await;
    }
}

/// Names of what memories point to, read once per update.
struct Names<'a> {
    conn: &'a Connection,
    projects: HashMap<ProjectId, String>,
    chats: HashMap<String, Option<String>>,
}

impl<'a> Names<'a> {
    fn new(conn: &'a Connection) -> Result<Self, StoreError> {
        Ok(Names {
            conn,
            projects: ops::list_projects(conn)?
                .into_iter()
                .map(|project| (project.id, project.name))
                .collect(),
            chats: HashMap::new(),
        })
    }

    fn chat_title(&mut self, chat: &str) -> Result<Option<String>, StoreError> {
        if let Some(title) = self.chats.get(chat) {
            return Ok(title.clone());
        }
        let title = match chat.parse::<ChatId>() {
            Ok(id) => match chats::get(self.conn, id)? {
                Some(record) => Some(record.title),
                None => mirrors::get(self.conn, id)?.map(|mirror| mirror.record().title),
            },
            Err(_) => None,
        };
        self.chats.insert(chat.to_owned(), title.clone());
        Ok(title)
    }

    fn actor(&mut self, actor: &Actor) -> Result<MemoryActorView, StoreError> {
        Ok(match actor {
            Actor::User => MemoryActorView::You,
            Actor::Cleanup => MemoryActorView::Cleanup,
            Actor::Agent { agent, chat } => MemoryActorView::Agent {
                agent: agent.clone(),
                chat_id: chat.clone(),
                chat_title: self.chat_title(chat)?,
            },
        })
    }

    fn row(&mut self, memory: &Memory) -> Result<MemoryRow, StoreError> {
        let general = memory.scope == ProjectId::GENERAL;
        Ok(MemoryRow {
            id: memory.id.to_string(),
            title: memory.title.clone(),
            text: memory.text.clone(),
            project_id: (!general).then(|| memory.scope.to_string()),
            project_name: if general {
                None
            } else {
                self.projects.get(&memory.scope).cloned()
            },
            source: self.actor(&memory.source)?,
            created_ms: memory.created_ms,
            changed_ms: memory.changed_ms,
            used_ms: memory.used_ms,
            end_ms: memory.end_ms,
            state: match memory.state {
                State::Active => MemoryStateView::Active,
                State::Archived => MemoryStateView::Archived,
                State::Trashed { at_ms } => MemoryStateView::Trashed {
                    erase_at_ms: at_ms.saturating_add(memory::TRASH_DAYS * DAY_MS),
                },
            },
            always_known: memory.always_known,
            sensitive: memory.sensitive,
        })
    }

    fn change(
        &mut self,
        entry: &Entry,
        memory: Option<&Memory>,
    ) -> Result<MemoryChangeRow, StoreError> {
        let mut fields = Vec::new();
        let mut text_before = None;
        // In the order the page names them.
        for (name, field) in [
            ("content", MemoryField::Text),
            ("scope", MemoryField::Scope),
            ("alwaysKnown", MemoryField::AlwaysKnown),
            ("sensitive", MemoryField::Sensitive),
            ("endMs", MemoryField::EndDate),
            ("state", MemoryField::State),
        ] {
            let Some(before) = entry.before.get(name) else {
                continue;
            };
            // A save's "before" is empty fields; that isn't a change.
            if entry.what == What::Saved {
                continue;
            }
            if field == MemoryField::Text {
                text_before = before["text"].as_str().map(str::to_owned);
            }
            fields.push(field);
        }
        Ok(MemoryChangeRow {
            id: entry.id.to_string(),
            memory_id: entry.memory.to_string(),
            kind: entry.what.into(),
            title: memory.map(|memory| memory.title.clone()),
            by: self.actor(&entry.by)?,
            at_ms: entry.at_ms,
            fields,
            text_before,
            can_undo: entry.what != What::Other
                && memory.is_some_and(|memory| memory.last_change == entry.id),
        })
    }
}

fn scope_matches(filter: &MemoryScopeFilter, scope: ProjectId) -> bool {
    match filter {
        MemoryScopeFilter::All => true,
        MemoryScopeFilter::General => scope == ProjectId::GENERAL,
        // A malformed ID matches nothing.
        MemoryScopeFilter::Project { project_id } => {
            project_id.parse::<ProjectId>().is_ok_and(|id| id == scope)
        }
    }
}

fn state_matches(filter: MemoryStateFilter, state: State) -> bool {
    matches!(
        (filter, state),
        (MemoryStateFilter::InUse, State::Active)
            | (MemoryStateFilter::Archived, State::Archived)
            | (MemoryStateFilter::Trash, State::Trashed { .. })
    )
}

fn kind_matches(filter: MemoryKindFilter, memory: &Memory) -> bool {
    match filter {
        MemoryKindFilter::All => true,
        MemoryKindFilter::AlwaysKnown => memory.always_known,
        MemoryKindFilter::LocalModelsOnly => memory.sensitive,
    }
}

/// The page's rows, read fresh.
pub(crate) fn load(store: &Store, filter: &MemoryFilter) -> Result<Vec<MemoryPageRow>, StoreError> {
    store.read(|conn| page(conn, filter))
}

fn page(conn: &Connection, filter: &MemoryFilter) -> Result<Vec<MemoryPageRow>, StoreError> {
    let mut names = Names::new(conn)?;
    let search = filter.search.trim();
    // Both sources are newest first.
    let candidates = if search.is_empty() {
        memory::all(conn)?
    } else {
        memory::keyword_candidates(conn, search)?
    };
    let mut rows = Vec::new();

    if filter.state == MemoryStateFilter::InUse && search.is_empty() {
        let by_id: HashMap<Uuid, &Memory> = candidates
            .iter()
            .map(|memory| (memory.id, memory))
            .collect();
        // Read more than shown: the scope filter can drop some.
        for entry in memory::changes(conn, None, RECENT_CHANGES * 8)? {
            let memory = by_id.get(&entry.memory).copied();
            let shown = match memory {
                Some(memory) => {
                    scope_matches(&filter.scope, memory.scope) && kind_matches(filter.kind, memory)
                }
                // Erased: its scope is gone with it.
                None => {
                    filter.scope == MemoryScopeFilter::All && filter.kind == MemoryKindFilter::All
                }
            };
            if !shown {
                continue;
            }
            rows.push(MemoryPageRow {
                key: format!("change:{}", entry.id),
                section: MemorySection::RecentChanges,
                item: MemoryPageItem::Change {
                    change: names.change(&entry, memory)?,
                },
            });
            if rows.len() == RECENT_CHANGES {
                break;
            }
        }
    }

    let mut shown: Vec<(usize, &Memory)> = candidates
        .iter()
        .filter(|memory| {
            scope_matches(&filter.scope, memory.scope)
                && state_matches(filter.state, memory.state)
                && kind_matches(filter.kind, memory)
        })
        .filter_map(|memory| {
            if search.is_empty() {
                return Some((0, memory));
            }
            let score = memory::score_for(search, memory);
            (score > 0).then_some((score, memory))
        })
        .collect();
    // Stable: equal scores stay newest first.
    shown.sort_by_key(|(score, _)| std::cmp::Reverse(*score));

    let section = |memory: &Memory| match memory.state {
        State::Active if memory.always_known => MemorySection::AlwaysKnown,
        State::Active => MemorySection::Memories,
        State::Archived => MemorySection::Archived,
        State::Trashed { .. } => MemorySection::Trash,
    };
    let mut known: Vec<&Memory> = shown
        .iter()
        .map(|(_, memory)| *memory)
        .filter(|memory| section(memory) == MemorySection::AlwaysKnown)
        .collect();
    if search.is_empty() {
        // The order they go into a chat in.
        known.sort_by_key(|memory| (memory.created_ms, memory.id));
    }
    let rest = shown
        .iter()
        .map(|(_, memory)| *memory)
        .filter(|memory| section(memory) != MemorySection::AlwaysKnown);
    for memory in known.into_iter().chain(rest) {
        rows.push(MemoryPageRow {
            key: format!("memory:{}", memory.id),
            section: section(memory),
            item: MemoryPageItem::Memory {
                memory: names.row(memory)?,
            },
        });
    }
    Ok(rows)
}

/// A memory's history, newest first. Empty for one that is erased or
/// doesn't exist.
pub(crate) fn history(conn: &Connection, id: Uuid) -> Result<Vec<MemoryChangeRow>, StoreError> {
    let Some(memory) = memory::get(conn, id)? else {
        return Ok(Vec::new());
    };
    let mut names = Names::new(conn)?;
    memory::changes(conn, Some(id), HISTORY)?
        .iter()
        .map(|entry| names.change(entry, Some(&memory)))
        .collect()
}

impl Screen for MemoryScreen {
    type Request = MemoryFilter;
    type State = Vec<MemoryPageRow>;
    type Patch = MemoryPatch;

    fn cares(&self, change: Change) -> bool {
        // Chats for their titles, projects for their names.
        matches!(change, Change::Memories | Change::Projects | Change::Chats)
    }

    fn update(
        &mut self,
        store: &Store,
        filter: &MemoryFilter,
        previous: Option<&Vec<MemoryPageRow>>,
        _changes: &[Change],
    ) -> Result<(Vec<MemoryPageRow>, Vec<MemoryPatch>), StoreError> {
        let rows = load(store, filter)?;
        let patches = match previous {
            None => vec![MemoryPatch::Reset { rows: rows.clone() }],
            Some(previous) => keyed_diff(previous, &rows, |row| row.key.clone())
                .into_iter()
                .map(|edit| match edit {
                    Edit::Insert { index, item } => MemoryPatch::Insert {
                        index: index as u32,
                        row: item,
                    },
                    Edit::Remove { index } => MemoryPatch::Remove {
                        index: index as u32,
                    },
                    Edit::Update { index, item } => MemoryPatch::Update {
                        index: index as u32,
                        row: item,
                    },
                })
                .collect(),
        };
        Ok((rows, patches))
    }

    fn deliver(&self, patches: Vec<MemoryPatch>) {
        self.listener.on_patches(patches);
    }
}

// A chat's memory lines.

/// Which memory tool a call is for: `save`, `find`, `update` or `trash`.
fn tool_kind(name: &str, input: &Value) -> Option<MemoryLineKind> {
    // Through the gateway's `call_tool`, the row keeps the tool's name.
    let name = input["name"].as_str().unwrap_or(name);
    let (_, what) = name.rsplit_once(MEMORY_TOOLS)?;
    match what {
        "save" => Some(MemoryLineKind::Saved),
        "update" => Some(MemoryLineKind::Changed),
        "trash" => Some(MemoryLineKind::Trashed),
        "find" => Some(MemoryLineKind::Found),
        _ => None,
    }
}

/// The memory IDs a tool row kept (`{"memories": [...]}`), in order.
fn kept_ids(kept: &str) -> Vec<Uuid> {
    let Ok(value) = serde_json::from_str::<Value>(kept) else {
        return Vec::new();
    };
    value["memories"]
        .as_array()
        .map(|ids| {
            ids.iter()
                .filter_map(|id| id.as_str()?.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The line a finished memory tool call shows, or `None` for any other
/// row: a call that runs, waits, failed or was denied stays a tool row.
pub(crate) fn line(
    conn: &Connection,
    chat: &str,
    name: &str,
    input: &Value,
    state: &ToolState,
    output: &str,
) -> Result<Option<MemoryLineView>, StoreError> {
    if *state != ToolState::Succeeded || !is_memory_call(name, input) {
        return Ok(None);
    }
    let Some(kind) = tool_kind(name, input) else {
        return Ok(None);
    };
    // The result names the memory first: `saved`, `changed`, `trashed`, or
    // the found ones in order.
    let ids = kept_ids(output);
    if kind == MemoryLineKind::Found {
        let memories = ids
            .into_iter()
            .map(|id| memory::get(conn, id).map(|current| reference(id, current.as_ref())))
            .collect::<Result<_, _>>()?;
        return Ok(Some(MemoryLineView {
            kind,
            memories,
            undo: None,
            undone: false,
            always_known: false,
            details: None,
            replacements: Vec::new(),
        }));
    }
    let Some(&id) = ids.first() else {
        // Older sensitive saves never had a receipt.
        return Ok(Some(MemoryLineView {
            kind,
            memories: Vec::new(),
            undo: None,
            undone: false,
            always_known: false,
            details: None,
            replacements: Vec::new(),
        }));
    };
    let what = match kind {
        MemoryLineKind::Saved => What::Saved,
        MemoryLineKind::Changed => What::Changed,
        _ => What::Trashed,
    };
    let result: Value = serde_json::from_str(output).unwrap_or_default();
    let change = result["change"].as_str().and_then(|id| id.parse().ok());
    let current = memory::get(conn, id)?;
    let (own, undo, undone) = change_status(conn, chat, id, current.as_ref(), what, change)?;
    let details = if result["approved"] == true && own {
        current
            .as_ref()
            .map(|memory| Names::new(conn)?.row(memory).map(Box::new))
            .transpose()?
    } else {
        None
    };
    let effects: Vec<aitvaras_model::MemoryEffect> =
        serde_json::from_value(result["replacements"].clone()).unwrap_or_default();
    let replacements = effects
        .into_iter()
        .map(|effect| {
            let id = effect.memory;
            let current = memory::get(conn, id)?;
            let (_, undo, undone) = change_status(
                conn,
                chat,
                id,
                current.as_ref(),
                What::Trashed,
                effect.change,
            )?;
            Ok(MemoryReplacementView {
                memory: reference(id, current.as_ref()),
                undo,
                undone,
            })
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    Ok(Some(MemoryLineView {
        kind,
        memories: vec![reference(id, current.as_ref())],
        undo,
        undone,
        always_known: own && current.as_ref().is_some_and(|memory| memory.always_known),
        details,
        replacements,
    }))
}

fn reference(id: Uuid, current: Option<&Memory>) -> MemoryRefView {
    MemoryRefView {
        id: id.to_string(),
        title: current.map(|memory| memory.title.clone()),
    }
}

/// Legacy saves have a unique memory ID. Edits and trash operations need
/// their exact change ID before offering Undo.
fn change_status(
    conn: &Connection,
    chat: &str,
    id: Uuid,
    current: Option<&Memory>,
    what: What,
    change: Option<Uuid>,
) -> Result<(bool, Option<MemoryUndoView>, bool), StoreError> {
    let entries = memory::changes(conn, Some(id), HISTORY)?;
    let own = entries.iter().position(|entry| {
        entry.what == what
            && matches!(&entry.by, Actor::Agent { chat: by, .. } if by == chat)
            && (what == What::Saved || change == Some(entry.id))
    });
    let Some(index) = own else {
        return Ok((false, None, false));
    };
    let entry = &entries[index];
    let undo = current
        .filter(|memory| memory.last_change == entry.id)
        .map(|_| MemoryUndoView {
            memory_id: id.to_string(),
            change_id: entry.id.to_string(),
        });
    let undone = entries[..index]
        .iter()
        .any(|later| later.undo_of == Some(entry.id));
    Ok((true, undo, undone))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tool_is_read_from_any_name_an_agent_gives_it() {
        let none = Value::Null;
        for (name, kind) in [
            ("mcp__aitvaras__aitvaras_memory_save", MemoryLineKind::Saved),
            ("aitvaras.aitvaras_memory_update", MemoryLineKind::Changed),
            ("codex.aitvaras_memory_trash", MemoryLineKind::Trashed),
            ("aitvaras_memory_find", MemoryLineKind::Found),
        ] {
            assert_eq!(tool_kind(name, &none), Some(kind), "{name}");
        }
        let through = serde_json::json!({"name": "aitvaras_memory_find", "memories": []});
        assert_eq!(
            tool_kind("mcp__aitvaras__call_tool", &through),
            Some(MemoryLineKind::Found)
        );
        assert_eq!(tool_kind("aitvaras_memory_forget", &none), None);
        assert_eq!(tool_kind("Bash", &none), None);
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn an_approved_receipt_reads_live_details_and_separate_replacement_undo() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(aitvaras_store::StoreConfig {
            path: dir.path().join("core.sqlite"),
            clock: aitvaras_testkit::ManualClock::new(),
            ids: aitvaras_testkit::SequentialIds::new(),
            readers: 2,
        })
        .unwrap();
        let (old, saved, changed) = store
            .write_blocking(|ctx| {
                let by = memory::By {
                    actor: Actor::Agent {
                        agent: "claude".into(),
                        chat: "chat".into(),
                    },
                    access: Some(memory::Access {
                        project: ProjectId::GENERAL,
                        local: false,
                    }),
                };
                let new = |title: &str, sensitive| memory::NewMemory {
                    title: title.into(),
                    text: "The live text.".into(),
                    scope: ProjectId::GENERAL,
                    sensitive,
                    always_known: true,
                    end_ms: None,
                };
                let old = memory::save(ctx, &new("Older note", false), &by)?;
                let changed = memory::trash_with_change(ctx, old, &by)?.unwrap();
                let saved = memory::save(ctx, &new("Current note", true), &by)?;
                Ok((old, saved, changed))
            })
            .unwrap();
        let output = serde_json::json!({
            "memories": [saved], "approved": true,
            "replacements": [{"memory": old, "change": changed}],
        })
        .to_string();
        let show = |chat| {
            store
                .read(|conn| {
                    line(
                        conn,
                        chat,
                        "aitvaras_memory_save",
                        &Value::Null,
                        &ToolState::Succeeded,
                        &output,
                    )
                })
                .unwrap()
                .unwrap()
        };
        let own = show("chat");
        assert!(own.undo.is_some());
        assert!(own.always_known);
        assert_eq!(
            own.details.as_ref().map(|row| row.text.as_str()),
            Some("The live text.")
        );
        assert_eq!(
            own.replacements[0]
                .undo
                .as_ref()
                .map(|undo| undo.change_id.as_str()),
            Some(changed.to_string().as_str())
        );
        let other = show("other");
        assert!(
            other.details.is_none() && other.undo.is_none() && other.replacements[0].undo.is_none()
        );
        store
            .write_blocking(move |ctx| memory::erase(ctx, saved))
            .unwrap();
        let erased = show("chat");
        assert!(
            erased.details.is_none() && erased.undo.is_none() && erased.memories[0].title.is_none()
        );
        assert!(erased.replacements[0].undo.is_some());
    }

    #[test]
    fn kept_ids_skip_what_isnt_an_id() {
        let id = Uuid::from_u128(7);
        let kept = format!(r#"{{"memories":["{id}","nope",3]}}"#);
        assert_eq!(kept_ids(&kept), vec![id]);
        assert!(kept_ids("not json").is_empty());
        assert!(kept_ids(r#"{"memories":"x"}"#).is_empty());
    }
}

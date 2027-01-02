//! A parent's subchats on one device, for the strip above its composer and
//! for their cards in it (#595; design/components/composer.md, "Subchats above
//! the composer"). An app that shows a parent asks each device in reach and
//! merges by [`SubchatRow::urgency`]. All of it comes from the app's own data,
//! so it costs no tokens, and no agent sees it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use aitvaras_chat::ChatService;
use aitvaras_model::ChatId;
use aitvaras_store::chats::{self, ChatRecord, ChatStatus};
use aitvaras_store::{Change, Store, StoreError, proposals, subchats};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::approvals::{self, ApprovalCardView};
use crate::chats::{ChatSummary, summary};
use crate::diff::{Edit, keyed_diff};
use crate::project_status::{ChatSignal, ProjectStatusKind, status_of};
use crate::proposals::ProposalView;
use crate::subscription::Screen;
use crate::transcript::{TranscriptItem, TranscriptRow, waiting_rows};
use crate::turn_activity::{ActivityEntry, Now, Turns};

/// One subchat that runs, waits or has something new.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct SubchatRow {
    pub chat: ChatSummary,
    /// What it does or waits for, in one line.
    pub step: String,
    /// The order of the rows, the most urgent first; also between devices.
    pub urgency: u32,
    /// When its turn began (Unix ms), while it runs or waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub since_ms: Option<u64>,
    /// Its open approvals, plans and questions, as its own transcript shows
    /// them. The user answers them with the subchat's ID.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<TranscriptRow>,
    /// Open approvals of Aitvaras's own tools, which have no row.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvals: Vec<ApprovalCardView>,
    /// Configuration proposals the user has to decide.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proposals: Vec<ProposalView>,
}

/// Applied in order, like [`crate::ProjectsPatch`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SubchatsPatch {
    Reset { subchats: Vec<SubchatRow> },
    Insert { index: u32, subchat: SubchatRow },
    Remove { index: u32 },
    Update { index: u32, subchat: SubchatRow },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait SubchatsListener: Send + Sync {
    fn on_patches(&self, patches: Vec<SubchatsPatch>);
}

/// Which chats a [`SubchatsScreen`] shows.
enum Scope {
    Under(ChatId),
    /// Every chat here with a card the user can answer (#700).
    Waiting,
}

pub(crate) struct SubchatsScreen {
    scope: Scope,
    pub(crate) service: Arc<ChatService>,
    pub(crate) listener: Arc<dyn SubchatsListener>,
    children: HashSet<ChatId>,
    /// The newest turn of each, kept so that an update reads only new rows.
    turns: HashMap<ChatId, Turns>,
}

impl SubchatsScreen {
    pub(crate) fn new(
        parent: ChatId,
        service: Arc<ChatService>,
        listener: Arc<dyn SubchatsListener>,
    ) -> Self {
        Self::with(Scope::Under(parent), service, listener)
    }

    /// The same rows for every chat that needs the user, whosever it is.
    pub(crate) fn waiting(service: Arc<ChatService>, listener: Arc<dyn SubchatsListener>) -> Self {
        Self::with(Scope::Waiting, service, listener)
    }

    fn with(scope: Scope, service: Arc<ChatService>, listener: Arc<dyn SubchatsListener>) -> Self {
        Self {
            scope,
            service,
            listener,
            children: HashSet::new(),
            turns: HashMap::new(),
        }
    }

    fn row(
        &mut self,
        conn: &Connection,
        record: &ChatRecord,
    ) -> Result<Option<SubchatRow>, StoreError> {
        let id = record.id;
        let chat = summary(conn, &self.service, record)?;
        let mut proposals: Vec<ProposalView> = Vec::new();
        if chat.proposal_waits {
            for proposal in proposals::shown(conn, id)? {
                // One its parent still has isn't the user's yet.
                if !aitvaras_store::subchats::with_parent(conn, id, proposal.id)? {
                    proposals.push(proposal.into());
                }
            }
        }
        let approvals = approvals::outside_transcript(conn, id)?;
        let cards = if record.status.is_active() {
            waiting_rows(conn, &self.service, id)?
        } else {
            Vec::new()
        };
        let quiet = !record.status.is_active()
            && !record.unseen
            && proposals.is_empty()
            && approvals.is_empty();
        if record.archived || quiet {
            self.turns.remove(&id);
            return Ok(None);
        }
        let mut since_ms = None;
        let mut doing = None;
        if record.status.is_active() {
            let turns = self.turns.entry(id).or_default();
            let total = record.rows;
            turns.load(
                (total > 0).then_some((total, total)),
                record.rev,
                total,
                |first, last| chats::range(conn, id, first, last),
                |since, first, last| chats::changed_since(conn, id, since, first, last),
            )?;
            let now = Now {
                active: true,
                waiting: record.status == ChatStatus::NeedsYou,
                streaming: "",
                thinking: "",
                reviewing: &[],
                turned_down: &BTreeSet::new(),
                stuck: None,
                total,
                files_here: false,
                asks: false,
                places: None,
            };
            if let Some(activity) = turns.current(&now) {
                since_ms = activity.started_ms;
                doing = activity.entries.last().map(said).or(activity.narration);
            }
        }
        let step = step(
            &chat,
            &cards,
            !approvals.is_empty(),
            !proposals.is_empty(),
            doing,
        );
        let signal = ChatSignal {
            state: chat.state,
            proposal_waits: chat.proposal_waits,
            stuck: chat.stuck.is_some(),
        };
        let waits = !approvals.is_empty() || !cards.is_empty();
        let urgency = match status_of(signal) {
            _ if waits => 0,
            Some(ProjectStatusKind::NeedsYou) => 0,
            Some(ProjectStatusKind::Failed) => 1,
            Some(ProjectStatusKind::Stuck) => 2,
            Some(ProjectStatusKind::Running) => 3,
            Some(ProjectStatusKind::Finished) => 4,
            None => 5,
        };
        Ok(Some(SubchatRow {
            chat,
            step,
            urgency,
            since_ms,
            cards,
            approvals,
            proposals,
        }))
    }
}

/// An entry of its activity in one line.
fn said(entry: &ActivityEntry) -> String {
    let text = entry.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = match &entry.label {
        Some(label) if text.is_empty() => label.clone(),
        Some(label) => format!("{label}: {text}"),
        None if text.is_empty() => entry.name.clone(),
        None => text,
    };
    line.chars().take(200).collect()
}

fn step(
    chat: &ChatSummary,
    cards: &[TranscriptRow],
    approvals: bool,
    proposals: bool,
    doing: Option<String>,
) -> String {
    use crate::chats::ChatState;
    if let Some(card) = cards.first() {
        return match card.item {
            TranscriptItem::Approval { .. } => "Wants to use a tool",
            TranscriptItem::Plan { .. } => "Has a plan for you to approve",
            _ => "Has a question for you",
        }
        .into();
    }
    if approvals {
        return "Wants to use a tool".into();
    }
    if proposals {
        return "Proposes a change to the settings".into();
    }
    if chat.stuck.is_some() {
        return "Isn't responding".into();
    }
    match chat.state {
        ChatState::Running => doing.unwrap_or_else(|| "Working".into()),
        ChatState::NeedsYou => "Waits for you".into(),
        ChatState::Finished | ChatState::Seen => "Finished".into(),
        ChatState::Failed => "Failed".into(),
        ChatState::Stopped => "Stopped".into(),
        ChatState::Moving => "Moving to another device".into(),
    }
}

impl Screen for SubchatsScreen {
    type Request = ();
    type State = Vec<SubchatRow>;
    type Patch = SubchatsPatch;

    fn cares(&self, change: Change) -> bool {
        match change {
            Change::Chats | Change::Approvals | Change::McpServers | Change::Projects => true,
            Change::Chat(chat) => self.children.contains(&chat),
            _ => false,
        }
    }

    fn start_over(&mut self) {
        self.turns.clear();
    }

    fn update(
        &mut self,
        store: &Store,
        _request: &(),
        previous: Option<&Vec<SubchatRow>>,
        _changes: &[Change],
    ) -> Result<(Vec<SubchatRow>, Vec<SubchatsPatch>), StoreError> {
        let now = store.now_ms();
        let mut rows = store.read(|conn| {
            let here = match self.scope {
                Scope::Under(parent) => subchats::here(conn, parent)?,
                Scope::Waiting => subchats::needing_user(conn)?,
            };
            self.children = here.iter().copied().collect();
            self.turns.retain(|id, _| self.children.contains(id));
            let mut rows = Vec::new();
            for id in here {
                if let Some(record) = chats::get(conn, id)? {
                    let row = self.row(conn, &record.at(now))?;
                    rows.extend(row.filter(|row| match self.scope {
                        Scope::Under(_) => true,
                        Scope::Waiting => crate::waiting::has_card(row),
                    }));
                }
            }
            Ok(rows)
        })?;
        // Chat IDs are in the order of their starts, and stay so.
        rows.sort_by_key(|row| row.urgency);
        let patches = match previous {
            None => vec![SubchatsPatch::Reset {
                subchats: rows.clone(),
            }],
            Some(previous) => keyed_diff(previous, &rows, |row| row.chat.id.clone())
                .into_iter()
                .map(|edit| match edit {
                    Edit::Insert { index, item } => SubchatsPatch::Insert {
                        index: index as u32,
                        subchat: item,
                    },
                    Edit::Remove { index } => SubchatsPatch::Remove {
                        index: index as u32,
                    },
                    Edit::Update { index, item } => SubchatsPatch::Update {
                        index: index as u32,
                        subchat: item,
                    },
                })
                .collect(),
        };
        Ok((rows, patches))
    }

    fn deliver(&self, patches: Vec<SubchatsPatch>) {
        self.listener.on_patches(patches);
    }
}

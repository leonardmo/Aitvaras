//! The activity log as a windowed list.
//!
//! The log can hold millions of entries, so an app never gets all of them.
//! It subscribes to a *window*:
//!
//! - [`WindowRequest::Tail`]: the newest `rows` entries. New entries arrive
//!   as `Append` (plus a `TrimFront` when the window is full). This is what
//!   an app shows while it follows the end of the list.
//! - [`WindowRequest::Around`]: the entries around one `seq`, for scrolling
//!   back, search results and "jump to". New entries at the end don't move
//!   this window; they only raise `newer` in a `Counts` patch, which drives
//!   "Jump to latest (N new)".
//!
//! Moving the window sends only the rows that enter it and the counts of
//! rows that leave it. Every patch is cheap no matter how long the log is:
//! a dense position index keeps window reads bounded after retention.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

use aitvaras_chat::servers;
use aitvaras_model::{
    ActivityEntry, ApprovalCard, ApprovalScope, CardState, ChatId, DecidedBy, Outcome, ProjectId,
};
use aitvaras_store::{Change, Store, StoreError, activity, approvals, chats, ops};
use serde::{Deserialize, Serialize};

use crate::metrics::Metrics;
use crate::subscription::Screen;
use crate::window::{self, WindowPlan};

/// Windows are capped so one subscription can't pull the whole log across.
pub const MAX_WINDOW_ROWS: u32 = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum WindowRequest {
    /// The newest `rows` entries, following new ones.
    Tail { rows: u32 },
    /// Up to `before` entries before `seq`, the entry itself and up to
    /// `after` entries after it.
    Around { seq: u64, before: u32, after: u32 },
}

impl Default for WindowRequest {
    fn default() -> Self {
        WindowRequest::Tail { rows: 200 }
    }
}

impl WindowRequest {
    /// The inclusive position range in a log of `total` entries.
    /// For Around, resolve the anchor ID to its position first.
    pub fn range(self, total: u64) -> Option<(u64, u64)> {
        if total == 0 {
            return None;
        }
        let (first, last) = match self {
            WindowRequest::Tail { rows } => {
                let rows = u64::from(rows.clamp(1, MAX_WINDOW_ROWS));
                (total.saturating_sub(rows - 1).max(1), total)
            }
            WindowRequest::Around { seq, before, after } => {
                // Each side gets half, and what the other one doesn't need:
                // the rows of a long folded turn all lie on one side.
                let most = u64::from(MAX_WINDOW_ROWS);
                let before =
                    u64::from(before).min((most / 2).max(most.saturating_sub(after.into())));
                let after = u64::from(after).min(most - before);
                // Not clamped to the end: the window stays where it was
                // asked to be and fills as entries arrive, never moving.
                let seq = seq.max(1);
                let first = seq.saturating_sub(before).max(1);
                let last = seq.saturating_add(after).min(total);
                (first, last)
            }
        };
        (first <= last).then_some((first, last))
    }
}

/// How an entry ended, for its icon and colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ActivityOutcome {
    Succeeded,
    Failed,
    Denied,
    Cancelled,
    Interrupted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ActivityRow {
    /// Stable sequence ID. Retention can leave gaps between IDs.
    pub seq: u64,
    pub id: String,
    pub tool: String,
    pub summary: String,
    pub detail: Option<String>,
    /// Warnings about commands (D30), such as "Deletes files", or "2
    /// deleted files" on a turn's entry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub warnings: Vec<String>,
    pub outcome: ActivityOutcome,
    /// One line on how it ended, such as "Ran after you allowed it once".
    pub outcome_text: String,
    pub project_name: Option<String>,
    /// The chat it happened in, while that chat exists here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default = None))]
    pub chat_title: Option<String>,
    pub created_ms: u64,
    /// An agent's command, which can be explained
    /// ([`crate::ExplainTarget::Activity`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default = false))]
    pub command: bool,
}

/// The titles of the chats whose entries are shown; `None`: not here (any more).
type Titles = HashMap<ChatId, Option<String>>;

fn title(conn: &rusqlite::Connection, chat: ChatId) -> Result<Option<String>, StoreError> {
    Ok(chats::get(conn, chat)?.map(|chat| chat.title))
}

impl ActivityRow {
    fn new(
        entry: &ActivityEntry,
        names: &HashMap<ProjectId, String>,
        titles: &Titles,
        card: Option<&ApprovalCard>,
    ) -> Self {
        let (outcome, outcome_text) = describe(&entry.outcome, card);
        ActivityRow {
            seq: entry.seq,
            id: entry.id.to_string(),
            tool: if aitvaras_model::AllowedCommand::from_tool(&entry.tool).is_some() {
                // A command from the project's list (#543), as the others.
                "pi.bash".to_owned()
            } else {
                entry.tool.clone()
            },
            summary: entry.summary.clone(),
            detail: entry.detail.clone(),
            warnings: entry.warnings.clone(),
            outcome,
            outcome_text,
            project_name: entry.project.and_then(|p| names.get(&p).cloned()),
            chat_title: entry
                .provenance
                .chat
                .and_then(|chat| titles.get(&chat).cloned().flatten()),
            created_ms: entry.created_ms,
            command: entry.provenance.chat.is_some() && aitvaras_chat::runs_command(&entry.tool),
        }
    }
}

/// The card the user answered for an entry, for what was said and where.
fn answered(
    conn: &rusqlite::Connection,
    entry: &ActivityEntry,
) -> Result<Option<ApprovalCard>, StoreError> {
    match &entry.outcome {
        Outcome::Succeeded {
            decided_by: DecidedBy::User { .. },
        }
        | Outcome::Failed {
            decided_by: DecidedBy::User { .. },
            ..
        }
        | Outcome::Denied { .. } => approvals::by_invocation(conn, entry.invocation),
        _ => Ok(None),
    }
}

/// `card` is the one the user answered, if there was one.
fn describe(outcome: &Outcome, card: Option<&ApprovalCard>) -> (ActivityOutcome, String) {
    // Only when it was another device than this one.
    let on = match card.map(|card| &card.state) {
        Some(CardState::Approved { on: Some(on), .. } | CardState::Denied { on: Some(on), .. }) => {
            format!(" on {on}")
        }
        _ => String::new(),
    };
    let how = |by: &DecidedBy| match by {
        DecidedBy::Policy => "automatically".to_owned(),
        DecidedBy::FullAccess => "without asking (Full access)".to_owned(),
        DecidedBy::Grant => "allowed for this project".to_owned(),
        DecidedBy::Reviewer => "after the reviewer checked it".to_owned(),
        DecidedBy::User { scope } => {
            // Each server has an answer of its own (D42).
            let words =
                card.and_then(|card| servers::answer_words(&card.tool, &card.detail, *scope));
            let identity = card
                .and_then(|card| servers::server_card(&card.tool, &card.detail))
                .is_some_and(|card| card.confirm.is_some());
            match (words, scope) {
                (Some(words), _) => format!("after you chose{on}: {words}"),
                _ if identity => format!("after you confirmed it{on}"),
                (_, ApprovalScope::Pair) => format!("after you connected these chats{on}"),
                (_, ApprovalScope::Once) => format!("after you allowed it once{on}"),
                (_, ApprovalScope::Project) => {
                    format!("after you allowed it for this project{on}")
                }
                (_, ApprovalScope::Servers { .. }) => {
                    format!("after you chose what it may do{on}")
                }
            }
        }
    };
    match outcome {
        Outcome::Succeeded { decided_by } => (
            ActivityOutcome::Succeeded,
            format!("Ran {}", how(decided_by)),
        ),
        Outcome::Failed { decided_by, error } => (
            ActivityOutcome::Failed,
            format!("Failed ({}): {error}", how(decided_by)),
        ),
        Outcome::Denied {
            reason: Some(reason),
        } => (
            ActivityOutcome::Denied,
            format!("You denied it{on}: {reason}"),
        ),
        Outcome::Denied { reason: None } => (ActivityOutcome::Denied, format!("You denied it{on}")),
        Outcome::Cancelled => (
            ActivityOutcome::Cancelled,
            "Stopped before it ran".to_owned(),
        ),
        Outcome::Interrupted => (
            ActivityOutcome::Interrupted,
            "Not run: Aitvaras quit while it waited for you".to_owned(),
        ),
        Outcome::Expired => (
            ActivityOutcome::Cancelled,
            "Not run: the agent stopped waiting for it".to_owned(),
        ),
    }
}

/// Applied in order. After each batch the app's rows equal the window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ActivityPatch {
    /// Replace everything.
    Reset {
        rows: Vec<ActivityRow>,
        /// Entries in the whole log.
        total: u64,
        /// Entries after the window's last row.
        newer: u64,
    },
    /// Rows added after the last row.
    Append { rows: Vec<ActivityRow> },
    /// Rows added before the first row.
    Prepend { rows: Vec<ActivityRow> },
    /// Drop this many rows from the start.
    TrimFront { count: u32 },
    /// Drop this many rows from the end.
    TrimBack { count: u32 },
    /// The log's size changed without the rows changing.
    Counts { total: u64, newer: u64 },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait ActivityListener: Send + Sync {
    fn on_patches(&self, patches: Vec<ActivityPatch>);
}

/// Search results, newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ActivitySearch {
    /// All matches, which may be more than `hits`.
    pub total: u64,
    pub hits: Vec<ActivityHit>,
    /// The words searched for, for highlighting.
    pub terms: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ActivityHit {
    /// Open it with `WindowRequest::Around { seq, .. }`.
    pub seq: u64,
    pub summary: String,
    pub created_ms: u64,
}

impl From<activity::SearchHits> for ActivitySearch {
    fn from(hits: activity::SearchHits) -> Self {
        ActivitySearch {
            total: hits.total,
            hits: hits
                .hits
                .into_iter()
                .map(|hit| ActivityHit {
                    seq: hit.seq,
                    summary: hit.summary,
                    created_ms: hit.created_ms,
                })
                .collect(),
            terms: hits.terms,
        }
    }
}

/// What the app holds: a position range in the current retention generation.
#[derive(Debug)]
pub(crate) struct WindowState {
    /// Inclusive; `None` when the window is empty.
    range: Option<(u64, u64)>,
    total: u64,
    generation: u64,
    names: Arc<HashMap<ProjectId, String>>,
    titles: Titles,
}

impl WindowState {
    fn newer(&self) -> u64 {
        match self.range {
            Some((_, last)) => self.total - last,
            None => 0,
        }
    }
}

pub(crate) struct ActivityScreen {
    pub(crate) listener: Arc<dyn ActivityListener>,
    pub(crate) metrics: Arc<Metrics>,
}

impl ActivityScreen {
    fn rows(
        &self,
        conn: &rusqlite::Connection,
        first: u64,
        last: u64,
        next: &mut WindowState,
    ) -> Result<Vec<ActivityRow>, StoreError> {
        let entries = activity::position_range(conn, first, last)?;
        self.metrics.rows_read(entries.len());
        for chat in entries.iter().filter_map(|entry| entry.provenance.chat) {
            if let Entry::Vacant(unknown) = next.titles.entry(chat) {
                unknown.insert(title(conn, chat)?);
            }
        }
        entries
            .iter()
            .map(|entry| {
                let card = answered(conn, entry)?;
                Ok(ActivityRow::new(
                    entry,
                    &next.names,
                    &next.titles,
                    card.as_ref(),
                ))
            })
            .collect()
    }
}

impl Screen for ActivityScreen {
    type Request = WindowRequest;
    type State = WindowState;
    type Patch = ActivityPatch;

    fn cares(&self, change: Change) -> bool {
        matches!(change, Change::Activity | Change::Projects | Change::Chats)
    }

    fn update(
        &mut self,
        store: &Store,
        request: &WindowRequest,
        previous: Option<&WindowState>,
        changes: &[Change],
    ) -> Result<(WindowState, Vec<ActivityPatch>), StoreError> {
        let request = *request;
        store.read(|conn| {
            let total = activity::count(conn)?;
            let generation = activity::generation(conn)?;
            let positioned = match request {
                WindowRequest::Around { seq, before, after } => WindowRequest::Around {
                    seq: activity::position(conn, seq.max(1), total)?,
                    before,
                    after,
                },
                tail => tail,
            };
            let range = positioned.range(total);
            // Project names are on every row, so a rename or delete resets
            // the window (rare). A new project changes no existing row.
            let (names, names_changed) = match previous {
                Some(previous) if !changes.contains(&Change::Projects) => {
                    (previous.names.clone(), false)
                }
                _ => {
                    let names: HashMap<ProjectId, String> = ops::list_projects(conn)?
                        .into_iter()
                        .map(|p| (p.id, p.name))
                        .collect();
                    let changed = previous.is_some_and(|previous| {
                        previous
                            .names
                            .iter()
                            .any(|(id, name)| names.get(id) != Some(name))
                    });
                    (Arc::new(names), changed)
                }
            };
            // So does another title of a chat with an entry in it.
            let mut titles = previous.map_or_else(Titles::new, |p| p.titles.clone());
            let mut titles_changed = false;
            if changes.contains(&Change::Chats) {
                for (chat, known) in &mut titles {
                    let now = title(conn, *chat)?;
                    titles_changed |= *known != now;
                    *known = now;
                }
            }
            let mut next = WindowState {
                range,
                total,
                generation,
                names,
                titles,
            };

            let steps = match previous {
                Some(previous)
                    if !names_changed && !titles_changed && previous.generation == generation =>
                {
                    window::plan(previous.range, range)
                }
                _ => WindowPlan::Reset,
            };
            let WindowPlan::Steps {
                trim_front,
                trim_back,
                prepend,
                append,
                kept: _,
            } = steps
            else {
                // A first load, a jump to rows the app doesn't have, or a
                // rename or retention clear.
                // Only of the chats that are shown now.
                next.titles.clear();
                let rows = match range {
                    Some((first, last)) => self.rows(conn, first, last, &mut next)?,
                    None => Vec::new(),
                };
                let newer = next.newer();
                return Ok((next, vec![ActivityPatch::Reset { rows, total, newer }]));
            };

            let mut patches = Vec::new();
            if trim_front > 0 {
                patches.push(ActivityPatch::TrimFront {
                    count: trim_front as u32,
                });
            }
            if trim_back > 0 {
                patches.push(ActivityPatch::TrimBack {
                    count: trim_back as u32,
                });
            }
            if let Some((first, last)) = prepend {
                patches.push(ActivityPatch::Prepend {
                    rows: self.rows(conn, first, last, &mut next)?,
                });
            }
            if let Some((first, last)) = append {
                patches.push(ActivityPatch::Append {
                    rows: self.rows(conn, first, last, &mut next)?,
                });
            }
            let (old_total, old_newer) =
                previous.map_or((0, 0), |previous| (previous.total, previous.newer()));
            if total != old_total || next.newer() != old_newer {
                patches.push(ActivityPatch::Counts {
                    total,
                    newer: next.newer(),
                });
            }
            Ok((next, patches))
        })
    }

    fn deliver(&self, patches: Vec<ActivityPatch>) {
        self.listener.on_patches(patches);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_ranges() {
        let tail = WindowRequest::Tail { rows: 3 };
        assert_eq!(tail.range(0), None);
        assert_eq!(tail.range(1), Some((1, 1)));
        assert_eq!(tail.range(3), Some((1, 3)));
        assert_eq!(tail.range(10), Some((8, 10)));
        // Zero rows still shows the newest entry.
        assert_eq!(WindowRequest::Tail { rows: 0 }.range(10), Some((10, 10)));
        assert_eq!(
            WindowRequest::Tail { rows: u32::MAX }.range(1_000_000),
            Some((1_000_000 - u64::from(MAX_WINDOW_ROWS) + 1, 1_000_000))
        );
    }

    #[test]
    fn around_ranges_clamp_to_the_log() {
        let around = |seq, before, after| WindowRequest::Around { seq, before, after };
        assert_eq!(around(5, 2, 2).range(10), Some((3, 7)));
        assert_eq!(around(1, 5, 5).range(10), Some((1, 6)));
        assert_eq!(around(10, 5, 5).range(10), Some((5, 10)));
        // Past the end (only bogus input): empty, not moved to the end.
        assert_eq!(around(99, 1, 1).range(10), None);
        assert_eq!(around(12, 3, 3).range(10), Some((9, 10)));
        assert_eq!(around(0, 1, 1).range(10), Some((1, 2)));
        assert_eq!(around(5, 1, 1).range(0), None);
    }

    #[test]
    fn one_side_of_a_window_gets_what_the_other_leaves() {
        let around = |before, after| {
            WindowRequest::Around {
                seq: 5_000,
                before,
                after,
            }
            .range(10_000)
        };
        assert_eq!(around(1_600, 150), Some((3_400, 5_150)));
        assert_eq!(around(150, 1_600), Some((4_850, 6_600)));
        assert_eq!(around(u32::MAX, u32::MAX), Some((4_000, 6_000)));
        assert_eq!(around(u32::MAX, 0), Some((3_000, 5_000)));
        assert_eq!(around(0, u32::MAX), Some((5_000, 7_000)));
    }
}

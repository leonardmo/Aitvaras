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
//! entries are numbered without gaps, so a window is a plain `seq` range.

use std::collections::HashMap;
use std::sync::Arc;

use aitvaras_model::{ActivityEntry, DecidedBy, Outcome, ProjectId};
use aitvaras_store::{Change, Store, StoreError, activity, ops};
use serde::{Deserialize, Serialize};

use crate::metrics::Metrics;
use crate::subscription::Screen;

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
    /// The inclusive `seq` range this window covers in a log of `total`
    /// entries. `None` when it's empty.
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
                let half = u64::from(MAX_WINDOW_ROWS / 2);
                // Not clamped to the end: the window stays where it was
                // asked to be and fills as entries arrive, never moving.
                let seq = seq.max(1);
                let first = seq.saturating_sub(u64::from(before).min(half)).max(1);
                let last = seq.saturating_add(u64::from(after).min(half)).min(total);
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
    /// Position in the log, from 1. Stable: use it as the row's identity.
    pub seq: u64,
    pub id: String,
    pub tool: String,
    pub summary: String,
    pub detail: Option<String>,
    pub outcome: ActivityOutcome,
    /// One line on how it ended, such as "Ran after you allowed it once".
    pub outcome_text: String,
    pub project_name: Option<String>,
    pub created_ms: u64,
}

impl ActivityRow {
    fn new(entry: &ActivityEntry, names: &HashMap<ProjectId, String>) -> Self {
        let (outcome, outcome_text) = describe(&entry.outcome);
        ActivityRow {
            seq: entry.seq,
            id: entry.id.to_string(),
            tool: entry.tool.clone(),
            summary: entry.summary.clone(),
            detail: entry.detail.clone(),
            outcome,
            outcome_text,
            project_name: entry.project.and_then(|p| names.get(&p).cloned()),
            created_ms: entry.created_ms,
        }
    }
}

fn describe(outcome: &Outcome) -> (ActivityOutcome, String) {
    let how = |by: &DecidedBy| match by {
        DecidedBy::Policy => "automatically",
        DecidedBy::Grant => "allowed for this project",
        DecidedBy::User {
            scope: aitvaras_model::ApprovalScope::Once,
        } => "after you allowed it once",
        DecidedBy::User {
            scope: aitvaras_model::ApprovalScope::Project,
        } => "after you allowed it for this project",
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
        } => (ActivityOutcome::Denied, format!("You denied it: {reason}")),
        Outcome::Denied { reason: None } => (ActivityOutcome::Denied, "You denied it".to_owned()),
        Outcome::Cancelled => (
            ActivityOutcome::Cancelled,
            "Stopped before it ran".to_owned(),
        ),
        Outcome::Interrupted => (
            ActivityOutcome::Interrupted,
            "Not run: Aitvaras quit while it waited for you".to_owned(),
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

/// What the app holds: a `seq` range of the log.
#[derive(Debug)]
pub(crate) struct WindowState {
    /// Inclusive; `None` when the window is empty.
    range: Option<(u64, u64)>,
    total: u64,
    names: Arc<HashMap<ProjectId, String>>,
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
        names: &HashMap<ProjectId, String>,
    ) -> Result<Vec<ActivityRow>, StoreError> {
        let entries = activity::range(conn, first, last)?;
        self.metrics.rows_read(entries.len());
        Ok(entries
            .iter()
            .map(|entry| ActivityRow::new(entry, names))
            .collect())
    }
}

impl Screen for ActivityScreen {
    type Request = WindowRequest;
    type State = WindowState;
    type Patch = ActivityPatch;

    fn cares(&self, change: Change) -> bool {
        matches!(change, Change::Activity | Change::Projects)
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
            let range = request.range(total);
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
            let next = WindowState {
                range,
                total,
                names,
            };

            let overlapping = match (previous, range) {
                (Some(previous), Some((first, last))) if !names_changed => match previous.range {
                    Some((old_first, old_last)) if first <= old_last && old_first <= last => {
                        Some((previous, old_first, old_last, first, last))
                    }
                    _ => None,
                },
                _ => None,
            };

            let Some((previous, old_first, old_last, first, last)) = overlapping else {
                // A first load, a jump to rows the app doesn't have, or a
                // rename. An empty window that fills (the log's first
                // entries) is an Append, like any other new row.
                if let Some(previous) = previous
                    && previous.range.is_none()
                    && !names_changed
                {
                    let mut patches = Vec::new();
                    if let Some((first, last)) = range {
                        patches.push(ActivityPatch::Append {
                            rows: self.rows(conn, first, last, &next.names)?,
                        });
                    }
                    if previous.total != total || next.newer() != 0 {
                        patches.push(ActivityPatch::Counts {
                            total,
                            newer: next.newer(),
                        });
                    }
                    return Ok((next, patches));
                }
                let rows = match range {
                    Some((first, last)) => self.rows(conn, first, last, &next.names)?,
                    None => Vec::new(),
                };
                let newer = next.newer();
                return Ok((next, vec![ActivityPatch::Reset { rows, total, newer }]));
            };

            let mut patches = Vec::new();
            if first > old_first {
                patches.push(ActivityPatch::TrimFront {
                    count: (first - old_first) as u32,
                });
            }
            if last < old_last {
                patches.push(ActivityPatch::TrimBack {
                    count: (old_last - last) as u32,
                });
            }
            if first < old_first {
                patches.push(ActivityPatch::Prepend {
                    rows: self.rows(conn, first, old_first - 1, &next.names)?,
                });
            }
            if last > old_last {
                patches.push(ActivityPatch::Append {
                    rows: self.rows(conn, old_last + 1, last, &next.names)?,
                });
            }
            if total != previous.total || next.newer() != previous.newer() {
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
}

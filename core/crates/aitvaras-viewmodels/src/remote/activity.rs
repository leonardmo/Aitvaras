//! A device's activity log on the user's other devices (D8): each device
//! keeps its own, and a device that may use it reads it there, as a window
//! like its own log.
//!
//! Entries can carry a whole tool output and a window has up to 2,000 of
//! them, more than one message takes. So long texts are cut here, and what
//! belongs together goes out in parts and reaches the app at once.

use std::sync::{Arc, Mutex};

use aitvaras_contain::lock;
use aitvaras_mesh::DeviceId;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use uuid::Uuid;

use super::commands::needs_screen;
use super::jobs::{Jobs, Progress};
use super::wire::{Action, Reply, ScreenSpec};
use crate::activity::{
    ActivityListener, ActivityPatch, ActivityRow, ActivitySearch, WindowRequest,
};
use crate::core::{Core, RemoteDevice, unexpected};
use crate::error::CoreError;
use crate::subscription::WindowSubscription;

/// The longest detail, and the longest other text of an entry, in bytes.
const MAX_DETAIL: usize = 4 * 1024;
const MAX_TEXT: usize = 2 * 1024;
/// Ends a detail that was cut: the app shows it as it is.
const REST: &str = "\n(Cut here. The rest is only in the log on that device.)";
/// How much of the log one message has.
const PIECE: usize = 256 * 1024;
/// Parts that may belong together; the other device queues no more.
const MAX_PARTS: usize = 128;

/// Patches of the log on their way; those up to `last` belong together.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogPart {
    pub patches: Vec<ActivityPatch>,
    pub last: bool,
}

/// Clearing old entries of a device's log from another one. It waits for the
/// user's answer on a card of that device, so it is a job ([`super::jobs`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ClearLog {
    /// The same `id` again starts nothing new.
    Start {
        id: Uuid,
        days: u32,
    },
    Result {
        id: Uuid,
    },
}

/// The answer to a [`ClearLog`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LogCleared {
    Runs,
    /// It waits for this card.
    Asks {
        card: String,
        summary: String,
    },
    /// How many entries; `None` when the user said no.
    Done {
        removed: Option<u64>,
    },
}

/// What other devices clear here; each comes to how many entries.
pub(super) type ClearJobs = Jobs<Option<u64>>;

pub(super) const LOOK_AGAIN: &str = "Look at the log again.";

/// For another device: only one with a screen, where a user looks and clicks.
pub(super) async fn clear(
    jobs: &ClearJobs,
    core: &Arc<Core>,
    from: DeviceId,
    action: ClearLog,
) -> Result<LogCleared, CoreError> {
    needs_screen(core, from).await?;
    let progress = match action {
        ClearLog::Start { id, days } => {
            let core = core.clone();
            jobs.start(from, id, |card| async move {
                core.clear_activity_for(days, &from, |id, summary| card.show(id, summary))
                    .await
            })?;
            jobs.card(from, id).await?
        }
        ClearLog::Result { id } => jobs.result(from, id).await?,
    };
    Ok(match progress {
        Progress::Runs => LogCleared::Runs,
        Progress::Asks { card, summary } => LogCleared::Asks { card, summary },
        Progress::Done(removed) => LogCleared::Done { removed: removed? },
    })
}

/// Takes the parts to the other device.
pub(super) trait Parts: Send + Sync {
    fn part(&self, part: LogPart);
}

/// Sends this device's log on.
pub(super) struct ForwardLog<T>(pub(super) Arc<T>);

impl<T: Parts> ActivityListener for ForwardLog<T> {
    fn on_patches(&self, patches: Vec<ActivityPatch>) {
        for part in parts(patches) {
            self.0.part(part);
        }
    }
}

fn cut(text: &mut String, most: usize) {
    if text.len() > most {
        text.truncate(text.floor_char_boundary(most));
        text.push('…');
    }
}

fn shortened(mut row: ActivityRow) -> ActivityRow {
    for text in [&mut row.tool, &mut row.summary, &mut row.outcome_text] {
        cut(text, MAX_TEXT);
    }
    if let Some(detail) = &mut row.detail {
        if detail.len() > MAX_DETAIL {
            cut(detail, MAX_DETAIL);
            detail.push_str(REST);
        }
    }
    row
}

/// `rows` in groups of about [`PIECE`] each, at least one.
fn groups(rows: Vec<ActivityRow>) -> Vec<Vec<ActivityRow>> {
    let (mut groups, mut here) = (vec![Vec::new()], 0);
    for row in rows.into_iter().map(shortened) {
        let weight = serde_json::to_vec(&row).map_or(0, |json| json.len());
        if here > 0 && here + weight > PIECE {
            groups.push(Vec::new());
            here = 0;
        }
        here += weight;
        if let Some(group) = groups.last_mut() {
            group.push(row);
        }
    }
    groups
}

/// The same changes in parts that each fit a message.
fn parts(patches: Vec<ActivityPatch>) -> Vec<LogPart> {
    let mut all = Vec::new();
    for patch in patches {
        match patch {
            ActivityPatch::Reset { rows, total, newer } => {
                let mut groups = groups(rows).into_iter();
                let rows = groups.next().unwrap_or_default();
                all.push(ActivityPatch::Reset { rows, total, newer });
                all.extend(groups.map(|rows| ActivityPatch::Append { rows }));
            }
            ActivityPatch::Append { rows } => {
                all.extend(
                    groups(rows)
                        .into_iter()
                        .map(|rows| ActivityPatch::Append { rows }),
                );
            }
            // Each group goes before the ones already there.
            ActivityPatch::Prepend { rows } => all.extend(
                groups(rows)
                    .into_iter()
                    .rev()
                    .map(|rows| ActivityPatch::Prepend { rows }),
            ),
            other => all.push(other),
        }
    }
    let count = all.len();
    all.into_iter()
        .enumerate()
        .map(|(at, patch)| LogPart {
            patches: vec![patch],
            last: at + 1 == count,
        })
        .collect()
}

/// Puts the parts together again.
#[derive(Default)]
struct Gathered(Vec<ActivityPatch>, usize);

impl Gathered {
    /// Everything up to the last part, once that is here.
    fn add(&mut self, part: LogPart) -> Option<Vec<ActivityPatch>> {
        // After a break the device starts over, also in the middle of it.
        if let Some(ActivityPatch::Reset { .. }) = part.patches.first() {
            *self = Gathered::default();
        }
        self.1 += 1;
        if self.1 > MAX_PARTS {
            // Nothing this app asked for: it waits for a fresh start.
            self.0.clear();
            return None;
        }
        self.0.extend(part.patches);
        part.last.then(|| std::mem::take(self).0)
    }
}

/// Matches in this device's log, for another device.
pub(super) async fn search(
    core: &Core,
    query: String,
    limit: u32,
) -> Result<ActivitySearch, CoreError> {
    let mut search = core.search_activity(query, limit).await?;
    for hit in &mut search.hits {
        cut(&mut hit.summary, MAX_TEXT);
    }
    Ok(search)
}

impl RemoteDevice {
    /// That device's own activity log, as [`Core::subscribe_activity`].
    pub fn subscribe_activity(
        &self,
        window: WindowRequest,
        listener: Arc<dyn ActivityListener>,
    ) -> WindowSubscription {
        let (sender, request) = watch::channel(window);
        let _guard = self.runtime.enter();
        let gathered = Mutex::new(Gathered::default());
        let subscription = self.client.subscribe::<LogPart, _>(
            self.device(),
            ScreenSpec::Activity { window },
            Some(request),
            move |parts| {
                for part in parts {
                    let all = lock(&gathered).add(part);
                    if let Some(all) = all {
                        listener.on_patches(all);
                    }
                }
            },
        );
        WindowSubscription::new(subscription, sender)
    }

    /// [`Core::clear_activity`] there. `on_approval` gets the card of that
    /// device, which [`RemoteDevice::approve`] and [`RemoteDevice::deny`]
    /// answer.
    pub async fn clear_activity(
        &self,
        days: u32,
        on_approval: impl FnOnce(String, String) + Send + 'static,
    ) -> Result<Option<u64>, CoreError> {
        let id = Uuid::new_v4();
        let action = |action| Action::ClearLog { action };
        let start = action(ClearLog::Start { id, days });
        let again = action(ClearLog::Result { id });
        let mut on_approval = Some(on_approval);
        self.job(start, again, "Look at its log", move |reply| match reply {
            Reply::LogCleared { state } => Ok(match state {
                LogCleared::Runs => None,
                LogCleared::Asks { card, summary } => {
                    if let Some(ask) = on_approval.take() {
                        ask(card, summary);
                    }
                    None
                }
                LogCleared::Done { removed } => Some(removed),
            }),
            _ => Err(unexpected()),
        })
        .await
    }

    /// Searches that device's log, as [`Core::search_activity`].
    pub async fn search_activity(
        &self,
        query: String,
        limit: u32,
    ) -> Result<ActivitySearch, CoreError> {
        match self.act(Action::SearchActivity { query, limit }).await? {
            Reply::ActivityHits { search } => Ok(search),
            _ => Err(unexpected()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(patch: ActivityPatch, last: bool) -> LogPart {
        LogPart {
            patches: vec![patch],
            last,
        }
    }

    fn reset(total: u64) -> ActivityPatch {
        ActivityPatch::Reset {
            rows: Vec::new(),
            total,
            newer: 0,
        }
    }

    fn append() -> ActivityPatch {
        ActivityPatch::Append { rows: Vec::new() }
    }

    /// The connection was lost between two parts: what came before is not
    /// mixed with the fresh start.
    #[test]
    fn a_fresh_start_drops_half_of_an_older_one() {
        let mut gathered = Gathered::default();
        assert_eq!(gathered.add(part(reset(1), false)), None);
        assert_eq!(gathered.add(part(append(), false)), None);
        assert_eq!(gathered.add(part(reset(2), false)), None);
        assert_eq!(
            gathered.add(part(append(), true)),
            Some(vec![reset(2), append()])
        );
    }

    /// A device that never ends its parts fills no memory here.
    #[test]
    fn parts_without_an_end_are_dropped_until_a_fresh_start() {
        let mut gathered = Gathered::default();
        for _ in 0..MAX_PARTS * 2 {
            assert_eq!(gathered.add(part(append(), false)), None);
        }
        assert!(gathered.0.is_empty());
        assert_eq!(gathered.add(part(append(), true)), None);
        assert_eq!(gathered.add(part(reset(3), true)), Some(vec![reset(3)]));
    }
}

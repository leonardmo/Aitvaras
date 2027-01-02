//! What the agent did in one turn, for the activity panel
//! (design/components/activity-panel.md).
//!
//! A turn is the rows from a user message (or the marker of a turn the
//! agent started itself) up to the next one. Its tool calls and progress
//! notes are grouped: the app shows them in the turn's panel, not as rows of
//! their own. Built only from stored rows and live state, so every device
//! with the rows shows the same panel, and a part the CLI didn't report is
//! missing rather than guessed.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};

use aitvaras_agents::transcript::{Marker, PLAN_TOOL, Row, RowTimes};
use aitvaras_agents::{PlanStep, StepStatus, TurnOutcome};
use aitvaras_model::{is_configuration_proposal_call, is_memory_call, is_memory_write};
use aitvaras_store::StoreError;
use aitvaras_store::chats::StoredRow;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::markdown::{MdBlock, Places};
use crate::said::{self, is_up_to, lead, streaming_lead};
use crate::transcript::{ToolRowState, label, one_line};
use crate::turn_facts::{self, Check, CheckResult, FileChange, Lines};
use crate::window::Range;
use aitvaras_model::CommandWarning;

/// Entries sent per panel, the newest.
const MAX_ENTRIES: usize = 200;
/// Calls that carry their output: those the panel can still be showing.
const DETAILED: usize = 4;
const MAX_LINES: usize = 8;
const MAX_LINE: usize = 160;
/// How far back a window looks for the start of its first turn.
const LOOK_BACK: u64 = 1_000;
const CHUNK: u64 = 100;
/// Text streaming in between tool calls that is this short may be a
/// narration sentence: it shows in the panel until it turns out longer.
const MAX_SENTENCE: usize = 240;
/// A long message this few calls before the turn's end is its answer; before
/// more, it was said on the way.
const LAST_CALLS: usize = 2;
/// Folders an answer's pictures are looked for in, besides the chat's.
const MAX_FOLDERS: usize = 8;
/// Files, checks and warnings sent per panel.
const MAX_FACTS: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum TurnPhase {
    Working,
    /// Waits for the user; the timer pauses.
    Waiting,
    Finished,
    Stopped,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ActivityStepState {
    Pending,
    Active,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ActivityStep {
    pub text: String,
    pub state: ActivityStepState,
}

/// What an entry is, for its icon and live view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ActivityKind {
    Narration,
    Terminal,
    Read,
    Search,
    Edit,
    Web,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ActivityEntry {
    /// The transcript row it is.
    pub seq: u64,
    /// Seconds since the turn started.
    pub at: Option<u32>,
    pub kind: ActivityKind,
    /// The tool's name; empty for narration.
    pub name: String,
    /// The command, file or query; or the sentence.
    pub text: String,
    /// The files a Read or an edit names, one each: a name may hold ", ",
    /// so nothing splits `text` again.
    #[serde(default)]
    pub files: Vec<String>,
    /// A call's state.
    pub state: Option<ToolRowState>,
    /// A few lines of what a recent or failed call returned, or of a small
    /// edit.
    pub detail: String,
    /// The call in plain words, such as "Searched the web", where the
    /// tool's name isn't one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub label: Option<String>,
    /// How a recent call went, in a few words: "8 results", "120 lines", a
    /// command's last line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub result: Option<String>,
}

/// One turn's panel, on the row that starts the turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct TurnActivity {
    pub phase: TurnPhase,
    /// False for a task too small for a panel: only the pill shows.
    pub panel: bool,
    /// The agent's plan, if it reported one.
    pub steps: Vec<ActivityStep>,
    /// Oldest first, at most the newest 200.
    pub entries: Vec<ActivityEntry>,
    /// Calls in the whole turn.
    pub calls: u32,
    /// Different files edited.
    pub files: u32,
    /// The newest sentence, or the agent's words in the box of a turn that is
    /// over. Without Markdown's marks.
    pub narration: Option<String>,
    /// The end of the model's reasoning summary, while it streams.
    pub thinking: Option<String>,
    /// Unix ms. Missing for turns from before rows kept their time.
    pub started_ms: Option<u64>,
    /// When the timer stopped: the turn ended or waits for the user.
    pub stopped_ms: Option<u64>,
    /// Time spent waiting for the user's answers.
    pub waited_ms: u64,
    /// The turn's first row, and the one the panel belongs below: after all
    /// the work so far, before a card that waits and before the answer. 0 from
    /// an older peer, whose panel goes below the row that carries it.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = 0))]
    pub first: u64,
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = 0))]
    pub below: u64,
    /// The files its edits changed, in the order of their first edit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default = []))]
    pub changes: Vec<FileChange>,
    /// The tests and checks it ran, each with its latest result.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default = []))]
    pub checks: Vec<CheckResult>,
    /// Commands it ran.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = 0))]
    pub commands: u32,
    /// What needs a look (D30, D33): a call the reviewer would have stopped,
    /// and commands with a warning that failed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default = []))]
    pub alerts: Vec<String>,
    /// The other commands with a warning, counted in one line: "2 commands
    /// deleted files, 1 ran on another computer".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub warned: Option<String>,
    /// Memories it saved, changed or moved to the trash.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = 0))]
    pub memories: u32,
    /// The running turn doesn't get on. An older peer sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub stuck: Option<TurnStuck>,
    /// Whether any of the turn's rows is among its details. Without one there
    /// is no Details button.
    #[serde(default = "yes")]
    #[cfg_attr(feature = "ffi", uniffi(default = true))]
    pub has_details: bool,
    /// `narration` and `thinking` with their formatting: paragraphs and list
    /// items only, each link with its host. An older peer sends none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default = []))]
    pub said: Vec<MdBlock>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default = []))]
    pub thought: Vec<MdBlock>,
    /// The turn is over, and something in it is open or waits for the user.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default = false))]
    pub open: bool,
}

/// From an older peer: its app decided by itself.
fn yes() -> bool {
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum StuckKind {
    /// No sign of life for two minutes, and no command runs.
    Silent,
    Network,
    Provider,
}

/// Why a running turn doesn't get on (chat.md, "Is it really working?").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct TurnStuck {
    pub kind: StuckKind,
    /// Unix ms.
    pub since_ms: u64,
    /// The sentence to show. Without one, the app counts from `since_ms`:
    /// "No sign of life for 2:14", with "Stop and continue".
    pub note: Option<String>,
}

impl TurnStuck {
    pub(crate) fn new(stuck: &aitvaras_chat::Stuck, agent: aitvaras_agents::AgentKind) -> Self {
        TurnStuck {
            kind: stuck.kind.into(),
            since_ms: stuck.since_ms,
            note: stuck.kind.note(agent),
        }
    }
}

impl From<aitvaras_chat::StuckKind> for StuckKind {
    fn from(kind: aitvaras_chat::StuckKind) -> Self {
        match kind {
            aitvaras_chat::StuckKind::Silent => StuckKind::Silent,
            aitvaras_chat::StuckKind::Offline | aitvaras_chat::StuckKind::Network => {
                StuckKind::Network
            }
            aitvaras_chat::StuckKind::Provider => StuckKind::Provider,
        }
    }
}

/// What grouping makes of one row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Placement {
    /// Shown in its turn's panel, not as a row.
    pub(crate) grouped: bool,
    /// Belongs to its turn's list of details.
    pub(crate) details: bool,
    /// Its "In short:" paragraph shows in the box.
    pub(crate) lead_in_panel: bool,
    pub(crate) activity: Option<TurnActivity>,
}

#[derive(Clone, Debug)]
struct Call {
    kind: ActivityKind,
    name: String,
    text: String,
    state: ToolRowState,
    detail: String,
    result: Option<String>,
    /// The files a Read or an edit names.
    files: Vec<String>,
    /// The files an edit counts as changed.
    counted: Vec<Counted>,
    /// The proposal it made or was refused for.
    proposal: Option<Uuid>,
    /// Stays a row of its own on a screen without a list of details: a
    /// warning (D30) or a memory operation.
    visible: bool,
    warnings: Vec<CommandWarning>,
    flagged: Option<String>,
    checks: Vec<Check>,
    /// The folder its command left Claude's shell in.
    moved_to: Option<String>,
    /// The folders its command ran in, from where its shell was.
    worked_in: Vec<String>,
    /// Claude Code took its shell back to where it started.
    went_back: bool,
    /// It changes a memory: an answer before it stays the answer.
    remembers: bool,
}

/// A turn's commands with a warning, counted for its summary.
#[derive(Default)]
struct Warned {
    ran: BTreeMap<CommandWarning, u32>,
    failed: u32,
    failed_kinds: BTreeSet<CommandWarning>,
}

impl Warned {
    fn add(&mut self, warnings: &[CommandWarning], failed: bool) {
        if warnings.is_empty() {
            return;
        }
        let kinds: BTreeSet<_> = warnings.iter().map(CommandWarning::kind).collect();
        if failed {
            self.failed += 1;
            self.failed_kinds.extend(kinds);
        } else {
            for kind in kinds {
                *self.ran.entry(kind).or_default() += 1;
            }
        }
    }

    fn ran(&self) -> Option<String> {
        let mut first = true;
        let mut noun = |count: u32| match (std::mem::take(&mut first), count) {
            (false, _) => "",
            (true, 1) => " command",
            (true, _) => " commands",
        };
        let parts: Vec<_> = self
            .ran
            .iter()
            .map(|(kind, count)| format!("{count}{} {}", noun(*count), kind.past()))
            .collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    fn failed(&self) -> Option<String> {
        let noun = if self.failed == 1 {
            "command"
        } else {
            "commands"
        };
        let labels: Vec<_> = self
            .failed_kinds
            .iter()
            .map(CommandWarning::label)
            .collect();
        (self.failed > 0).then(|| {
            format!(
                "{} {noun} with a warning failed: {}",
                self.failed,
                labels.join(", ")
            )
        })
    }
}

/// One file of an edit.
#[derive(Clone, Debug)]
struct Counted {
    path: String,
    /// What it was renamed to, if it was.
    moved: Option<String>,
    lines: Lines,
}

#[derive(Clone, Debug)]
enum Brief {
    Start,
    /// A message from Aitvaras.
    Notice,
    Narration(String),
    Answer {
        /// Its "In short:" paragraph, and whether that says something is open.
        lead: Option<(String, bool)>,
        /// That paragraph is all there is.
        only_lead: bool,
        /// All of it, when it is one sentence.
        sentence: Option<String>,
        /// Next messages it suggests. None for an answer that asks something.
        suggestions: Vec<String>,
    },
    Call(Box<Call>),
    Plan(Vec<ActivityStep>),
    Card {
        answered: bool,
        /// It asks to change a memory, which settles nothing else.
        remembers: bool,
    },
    Stopped {
        failed: bool,
    },
    /// An outage cut it off, and the next turn goes on.
    Reconnected,
    /// A quiet note, such as a compaction.
    Note,
    Other,
}

#[derive(Clone, Debug)]
struct Digest {
    brief: Brief,
    times: Option<RowTimes>,
}

/// What changes a panel besides rows.
pub(crate) struct Now<'a> {
    /// The chat's turn runs or waits.
    pub(crate) active: bool,
    pub(crate) waiting: bool,
    pub(crate) streaming: &'a str,
    pub(crate) thinking: &'a str,
    /// Rows of requests the Auto reviewer judges: they don't need the user.
    pub(crate) reviewing: &'a [u64],
    /// Rows of proposals that were turned down: they stay in the chat, where
    /// the user can allow them again ([`Turns::proposals`] has the calls).
    pub(crate) turned_down: &'a BTreeSet<u64>,
    pub(crate) stuck: Option<&'a TurnStuck>,
    pub(crate) total: u64,
    /// The chat's files are on this device: a copy of another device's
    /// chat and a screen served to another device name no file there.
    pub(crate) files_here: bool,
    /// Something below the chat's last turn waits for the user: a proposal, a
    /// subchat to start.
    pub(crate) asks: bool,
    /// Where the box's words find files.
    pub(crate) places: Option<&'a Places>,
}

/// The digested rows around a window, kept between updates so that each one
/// reads only the rows that changed.
#[derive(Default)]
pub(crate) struct Turns {
    rows: BTreeMap<u64, Digest>,
    held: Option<Range>,
    rev: u64,
    /// The boxes' words by the row they come from, since files are looked up
    /// for them.
    boxes: Mutex<BTreeMap<u64, (String, Vec<MdBlock>)>>,
}

impl Turns {
    /// Holds the rows of every turn the window touches.
    pub(crate) fn load(
        &mut self,
        window: Option<Range>,
        rev: u64,
        total: u64,
        read: impl Fn(u64, u64) -> Result<Vec<StoredRow>, StoreError>,
        changed: impl Fn(u64, u64, u64) -> Result<Vec<StoredRow>, StoreError>,
    ) -> Result<(), StoreError> {
        let Some((first, last)) = window else {
            *self = Turns::default();
            return Ok(());
        };
        if rev != self.rev {
            self.boxes = Mutex::default();
        }
        let fits = self.held.is_some_and(|(low, high)| {
            low <= first
                && first - low <= LOOK_BACK
                // New rows at the end of what is held are read as changes.
                && (last <= high || high <= total && first <= high)
        });
        if !fits {
            self.rows.clear();
            let mut low = first;
            self.add(read(first, last)?);
            while low > 1 && first - low < LOOK_BACK && !self.starts(low) {
                let from = low.saturating_sub(CHUNK).max(1);
                self.add(read(from, low - 1)?);
                low = from;
                // Only the nearest start matters.
                if let Some((start, _)) = self
                    .rows
                    .range(..first)
                    .rev()
                    .find(|(_, row)| matches!(row.brief, Brief::Start))
                {
                    low = *start;
                }
            }
            self.rows = self.rows.split_off(&low);
            self.held = Some((low, last));
            self.rev = rev;
        } else if let Some((low, high)) = self.held {
            if rev != self.rev {
                self.add(changed(self.rev, low, high.max(last))?);
                self.rev = rev;
            }
            if last > high {
                self.add(read(high + 1, last)?);
            }
            self.rows.split_off(&(total + 1));
            self.held = Some((low, high.max(last)));
        }
        // The last turn's end, when the window stops inside it.
        if let Some((low, mut high)) = self.held {
            while high < total
                && high - last < LOOK_BACK
                && !self
                    .rows
                    .range(last + 1..)
                    .any(|(_, row)| matches!(row.brief, Brief::Start))
            {
                let to = (high + CHUNK).min(total);
                self.add(read(high + 1, to)?);
                high = to;
            }
            self.held = Some((low, high));
        }
        Ok(())
    }

    fn starts(&self, seq: u64) -> bool {
        matches!(
            self.rows.get(&seq),
            Some(Digest {
                brief: Brief::Start,
                ..
            })
        )
    }

    fn add(&mut self, rows: Vec<StoredRow>) {
        for row in rows {
            self.rows.insert(row.seq, digest(&row.json));
        }
    }

    /// The held calls that name a proposal, with its ID.
    pub(crate) fn proposals(&self) -> impl Iterator<Item = (u64, Uuid)> {
        self.rows.iter().filter_map(|(seq, row)| match &row.brief {
            Brief::Call(call) => Some((*seq, call.proposal?)),
            _ => None,
        })
    }

    /// The folders the agent's commands ran in before the row `seq` of the
    /// same turn, newest first. Relative ones count from the chat's folder.
    pub(crate) fn worked_in(&self, seq: u64) -> Vec<String> {
        let turns = self.turns();
        let Some(turn) = turns
            .iter()
            .rev()
            .find(|turn| turn.rows.first().is_some_and(|(first, _)| *first <= seq))
        else {
            return Vec::new();
        };
        let mut folders: Vec<String> = Vec::new();
        let mut shell: Option<String> = None;
        for (_, call) in turn.calls().take_while(|(call, _)| *call < seq) {
            let never_ran = matches!(
                call.state,
                ToolRowState::WaitingForApproval | ToolRowState::Denied | ToolRowState::NotRun
            );
            if call.kind != ActivityKind::Terminal || never_ran {
                continue;
            }
            let ran_in: Vec<String> = match call.worked_in.is_empty() {
                true => shell.iter().cloned().collect(),
                false => call
                    .worked_in
                    .iter()
                    .filter_map(|to| turn_facts::within(shell.as_deref(), Some(to.clone())))
                    .collect(),
            };
            for at in ran_in {
                folders.retain(|folder| *folder != at);
                folders.push(at);
            }
            // After a failure it is back where it was.
            if call.went_back {
                shell = None;
            } else if call.state == ToolRowState::Succeeded {
                shell = turn_facts::within(shell.as_deref(), call.moved_to.clone());
            }
        }
        folders.into_iter().rev().take(MAX_FOLDERS).collect()
    }

    /// The words of a box. The answer in the row `seq` ends with them.
    fn boxed(&self, seq: u64, text: &str, places: &Places) -> Vec<MdBlock> {
        let mut boxes = self.boxes.lock().unwrap_or_else(PoisonError::into_inner);
        match boxes.get(&seq) {
            Some((held, blocks)) if held == text => blocks.clone(),
            _ => {
                let blocks = said::blocks(text, &places.and_worked_in(self.worked_in(seq)));
                boxes.insert(seq, (text.to_owned(), blocks.clone()));
                blocks
            }
        }
    }

    /// The turn at the chat's end, if it is held.
    fn newest(&self, total: u64) -> Option<Turn<'_>> {
        self.turns()
            .pop()
            .filter(|turn| turn.rows.last().is_some_and(|(seq, _)| *seq == total))
    }

    /// The next messages the last answer suggests, if the chat ends with it.
    pub(crate) fn suggestions(&self, total: u64) -> Vec<String> {
        let Some(turn) = self.newest(total) else {
            return Vec::new();
        };
        for (_, row) in turn.rows.iter().rev() {
            match &row.brief {
                Brief::Answer { suggestions, .. } => return suggestions.clone(),
                Brief::Stopped { .. } => break,
                _ => {}
            }
        }
        Vec::new()
    }

    /// What the turn at the chat's end does.
    pub(crate) fn current(&self, now: &Now<'_>) -> Option<TurnActivity> {
        let turn = self.newest(now.total)?;
        turn.activity(Some(now)).map(|(activity, _)| activity)
    }

    /// The part of the streaming text that shows in the chat. A sentence
    /// may still be narration, and the "In short:" paragraph belongs to the
    /// box: as rows they would appear and go again.
    pub(crate) fn streamed<'a>(&self, now: &Now<'a>) -> &'a str {
        let works = now.active
            && self
                .newest(now.total)
                .is_some_and(|turn| turn.calls().next().is_some());
        if works {
            streaming_parts(now.streaming).1
        } else {
            now.streaming
        }
    }

    fn turns(&self) -> Vec<Turn<'_>> {
        let mut turns: Vec<Turn<'_>> = Vec::new();
        for (seq, row) in &self.rows {
            // Aitvaras opens a turn with a notice: to get ready for a Move,
            // or to sum the chat up. It comes after the answer of the one
            // before; stored rows don't tell it from other notices.
            let opens = matches!(row.brief, Brief::Notice)
                && turns.last().is_some_and(|turn| {
                    let last = turn.rows.last();
                    last.is_some_and(|(_, row)| matches!(row.brief, Brief::Answer { .. }))
                });
            if turns.is_empty() || opens || matches!(row.brief, Brief::Start) {
                turns.push(Turn::default());
            }
            if let Some(turn) = turns.last_mut() {
                turn.rows.push((*seq, row));
            }
        }
        turns
    }

    /// Where the window's rows go. Rows without an entry are ordinary.
    pub(crate) fn place(&self, window: Option<Range>, now: &Now<'_>) -> BTreeMap<u64, Placement> {
        let mut placed = BTreeMap::<u64, Placement>::new();
        let Some((first, last)) = window else {
            return placed;
        };
        let turns = self.turns();
        let count = turns.len();
        for (index, turn) in turns.into_iter().enumerate() {
            let (Some((low, start)), Some((high, _))) = (turn.rows.first(), turn.rows.last())
            else {
                continue;
            };
            if *high < first || *low > last {
                continue;
            }
            let running = now.active && index + 1 == count && *high == now.total;
            let Some((mut activity, mut rows)) = turn.activity(running.then_some(now)) else {
                continue;
            };
            rows.grouped.retain(|seq| !now.turned_down.contains(seq));
            rows.details.retain(|seq| !now.turned_down.contains(seq));
            activity.has_details = !rows.details.is_empty();
            if activity.phase == TurnPhase::Finished {
                activity.open |= now.asks && index + 1 == count && *high == now.total;
            }
            if let (Some((seq, text)), Some(places)) = (&rows.words, now.places) {
                activity.said = self.boxed(*seq, text, places);
            }
            if !now.files_here {
                // No file to preview here: the entries keep their text.
                for entry in &mut activity.entries {
                    entry.files.clear();
                }
            }
            let shown = |seq: &&u64| (first..=last).contains(*seq);
            for seq in rows.grouped.iter().filter(shown) {
                placed.entry(*seq).or_default().grouped = true;
            }
            for seq in rows.details.iter().filter(shown) {
                placed.entry(*seq).or_default().details = true;
            }
            if let Some(seq) = rows.lead.as_ref().filter(shown) {
                placed.entry(*seq).or_default().lead_in_panel = true;
            }
            // On the message that started it, or on the turn's first row
            // in the window when that one is far above.
            let anchor = if *low >= first && matches!(start.brief, Brief::Start | Brief::Notice) {
                *low
            } else {
                rows.grouped
                    .iter()
                    .copied()
                    .find(|seq| (first..=last).contains(seq))
                    .unwrap_or((*low).max(first))
            };
            placed.entry(anchor).or_default().activity = Some(activity);
        }
        placed
    }
}

/// Which of a turn's rows its panel replaces.
struct Rows {
    grouped: BTreeSet<u64>,
    details: BTreeSet<u64>,
    /// The one whose "In short:" the box shows, and its words.
    lead: Option<u64>,
    words: Option<(u64, String)>,
}

#[derive(Default)]
struct Turn<'a> {
    rows: Vec<(u64, &'a Digest)>,
}

impl Turn<'_> {
    fn calls(&self) -> impl Iterator<Item = (u64, &Call)> {
        self.rows.iter().filter_map(|(seq, row)| match &row.brief {
            Brief::Call(call) => Some((*seq, &**call)),
            _ => None,
        })
    }

    /// The panel and the rows it replaces; `None` without anything to show.
    /// `now` only while the turn runs.
    fn activity(&self, now: Option<&Now<'_>>) -> Option<(TurnActivity, Rows)> {
        let steps = self
            .rows
            .iter()
            .rev()
            .find_map(|(_, row)| match &row.brief {
                Brief::Plan(steps) => Some(steps.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let calls = self.calls().count();
        let answered = |row: &Digest| matches!(row.brief, Brief::Card { answered: true, .. });
        if calls == 0
            && steps.is_empty()
            && now.is_none()
            && !self.rows.iter().any(|(_, row)| answered(row))
        {
            return None;
        }
        // Text before a later call is a progress note even if the CLI
        // doesn't say so (Claude's), unless that call only changes a memory.
        // While the turn runs, its newest text may still become one.
        let work = || self.calls().filter(|(_, call)| !call.remembers);
        let last_call = work().last().map(|(seq, _)| seq);
        let quiet = |row: &Digest| match &row.brief {
            Brief::Call(call) => call.remembers,
            Brief::Plan(_) => true,
            _ => false,
        };
        let last_row = (self.rows.iter().rev())
            .find(|(_, row)| !quiet(row))
            .map(|(seq, _)| *seq);
        let open = calls > 0 && now.is_some_and(|now| !now.waiting);
        // Once the turn is over, its answer stays in the chat also when a
        // call came after it, such as saving a memory.
        let answers = || {
            let rows = self.rows.iter().rev();
            rows.filter_map(|(seq, row)| match &row.brief {
                Brief::Answer { lead, sentence, .. } => Some((*seq, lead, sentence)),
                _ => None,
            })
        };
        let answer = now.is_none().then(|| {
            answers()
                .find(|(_, lead, _)| lead.is_some())
                .or_else(|| {
                    answers()
                        .find(|(_, _, sentence)| sentence.is_none())
                        .filter(|(seq, ..)| {
                            work().filter(|(call, _)| call > seq).count() <= LAST_CALLS
                        })
                })
                .map(|(seq, ..)| seq)
        });
        let answer = answer.flatten();
        let note = |seq: u64| last_call.is_some_and(|call| seq < call) && Some(seq) != answer;
        let held = |seq: u64| open && last_row == Some(seq);
        // The reply whose words the box has. Nothing was done after any of
        // these, so what one says is open still is, unless the user answered
        // a card since. The others stay in the chat in full.
        let boxed = {
            let settles = |row: &Digest| {
                let card = &row.brief;
                matches!(
                    card,
                    Brief::Card {
                        answered: true,
                        remembers: false
                    }
                )
            };
            let answer = (self.rows.iter().rev()).find(|(_, row)| settles(row));
            let since = answer.map_or(0, |(seq, _)| *seq);
            let said = || {
                answers().filter_map(|(seq, lead, _)| {
                    let (_, open) = lead.as_ref().filter(|_| calls > 0 && !note(seq))?;
                    Some((seq, *open))
                })
            };
            let newest = said()
                .find(|(seq, open)| *open && *seq > since)
                .or_else(|| said().next());
            newest.map(|(seq, _)| seq)
        };
        let notes = self
            .rows
            .iter()
            .filter(|(seq, row)| match &row.brief {
                Brief::Narration(_) => true,
                Brief::Answer { sentence, .. } => sentence.is_some() && note(*seq),
                _ => false,
            })
            .count();
        // The pill alone shows one note; more need the panel's history.
        let panel = calls >= 2 || calls == 1 && notes >= 2 || !steps.is_empty();

        let started = self
            .rows
            .first()
            .filter(|(_, row)| matches!(row.brief, Brief::Start))
            .and_then(|(_, row)| row.times)
            .map(|times| times.started_ms);
        let since = |times: Option<RowTimes>| {
            let ms = times?.started_ms.saturating_sub(started?);
            Some(u32::try_from(ms / 1000).unwrap_or(u32::MAX))
        };
        let detailed: BTreeSet<u64> = {
            let all: Vec<u64> = self.calls().map(|(seq, _)| seq).collect();
            all.iter().rev().take(DETAILED).copied().collect()
        };

        let mut grouped = BTreeSet::new();
        let mut entries = Vec::new();
        let mut details = BTreeSet::new();
        let mut lead_row = None;
        let mut finished = None;
        let mut below = self.rows.first().map_or(0, |(seq, _)| *seq);
        let mut card_waits = false;
        let mut files: Vec<FileChange> = Vec::new();
        // Where each name a file had is in `files`.
        let mut names: BTreeMap<&str, usize> = BTreeMap::new();
        let mut checks: Vec<Check> = Vec::new();
        let mut folder: Option<String> = None;
        let (mut commands, mut memories) = (0u32, 0u32);
        let mut alerts = Vec::new();
        let mut warned = Warned::default();
        let mut narration = None;
        let mut waited = 0;
        let mut waiting_since = None;
        let mut ended = None;
        let mut failed = None;
        for (seq, row) in &self.rows {
            ended = ended.max(row.times.map(|times| times.changed_ms));
            let detail = match &row.brief {
                Brief::Narration(_) | Brief::Call(_) => true,
                Brief::Answer {
                    sentence,
                    only_lead,
                    ..
                } => {
                    note(*seq)
                        || held(*seq) && (sentence.is_some() || *only_lead && boxed == Some(*seq))
                }
                Brief::Note => note(*seq),
                // Nobody can answer a card once its turn is over.
                Brief::Card { answered, .. } => {
                    let asks = !answered && now.is_some_and(|now| !now.reviewing.contains(seq));
                    card_waits |= asks;
                    !asks
                }
                // The running panel has the steps itself.
                Brief::Plan(_) => now.is_none(),
                Brief::Start
                | Brief::Notice
                | Brief::Stopped { .. }
                | Brief::Reconnected
                | Brief::Other => false,
            };
            if detail {
                details.insert(*seq);
            }
            // While it runs, below the work; then below all the turn says. What
            // the chat notes afterwards stays below the box.
            let ends = || match row.brief {
                Brief::Answer { .. } | Brief::Stopped { .. } => true,
                // A proposal that was turned down stays in the chat.
                Brief::Call(_) => true,
                _ => false,
            };
            if !card_waits
                && (detail || matches!(row.brief, Brief::Plan(_)) || now.is_none() && ends())
            {
                below = *seq;
            }
            match &row.brief {
                Brief::Narration(text)
                | Brief::Answer {
                    sentence: Some(text),
                    ..
                } if matches!(row.brief, Brief::Narration(_)) || note(*seq) => {
                    grouped.insert(*seq);
                    narration = Some(text.clone());
                    entries.push(ActivityEntry {
                        seq: *seq,
                        at: since(row.times),
                        kind: ActivityKind::Narration,
                        name: String::new(),
                        text: said::unmarked(text),
                        files: Vec::new(),
                        state: None,
                        detail: String::new(),
                        label: None,
                        result: None,
                    });
                }
                Brief::Call(call) => {
                    let bad = matches!(call.state, ToolRowState::Failed | ToolRowState::Denied);
                    // A lone call that went wrong stays a row: the pill
                    // has no history to find it in.
                    if !call.visible && (panel || !bad) {
                        grouped.insert(*seq);
                    }
                    if call.kind == ActivityKind::Edit && call.state == ToolRowState::Succeeded {
                        for counted in &call.counted {
                            count(&mut files, &mut names, counted);
                        }
                    }
                    for check in &call.checks {
                        let mut check = check.clone();
                        // Claude's shell stays where a command went.
                        check.folder = turn_facts::within(folder.as_deref(), check.folder);
                        turn_facts::add(&mut checks, check);
                    }
                    // After a failure it is back where it was.
                    if call.went_back {
                        folder = None;
                    } else if call.state == ToolRowState::Succeeded {
                        folder = turn_facts::within(folder.as_deref(), call.moved_to.clone());
                    }
                    let ran = !matches!(
                        call.state,
                        ToolRowState::WaitingForApproval
                            | ToolRowState::Denied
                            | ToolRowState::NotRun
                    );
                    // Not a look at one that runs in the background, or its end.
                    let command = call.kind == ActivityKind::Terminal
                        && !["bashoutput", "killshell"]
                            .iter()
                            .any(|tool| call.name.eq_ignore_ascii_case(tool));
                    commands += u32::from(ran && command);
                    memories += u32::from(call.remembers && call.state == ToolRowState::Succeeded);
                    if ran {
                        // One line per call: the reviewer's says more.
                        match &call.flagged {
                            Some(why) if alerts.len() < MAX_FACTS => {
                                alerts.push(format!("The reviewer would have stopped this: {why}"))
                            }
                            Some(_) => {}
                            None => {
                                warned.add(&call.warnings, call.state == ToolRowState::Failed);
                            }
                        }
                    }
                    entries.push(ActivityEntry {
                        seq: *seq,
                        at: since(row.times),
                        kind: call.kind,
                        name: call.name.clone(),
                        text: call.text.clone(),
                        files: call.files.clone(),
                        state: Some(call.state),
                        detail: if bad || detailed.contains(seq) {
                            call.detail.clone()
                        } else {
                            String::new()
                        },
                        label: label(&call.name, call.state),
                        result: call.result.clone().filter(|_| detailed.contains(seq)),
                    });
                }
                Brief::Plan(_) => {
                    grouped.insert(*seq);
                }
                Brief::Answer {
                    sentence: Some(text),
                    ..
                } if held(*seq) && boxed != Some(*seq) => {
                    grouped.insert(*seq);
                    narration = Some(text.clone());
                }
                Brief::Answer {
                    lead: Some(lead),
                    only_lead,
                    ..
                } if boxed == Some(*seq) => {
                    lead_row = Some(*seq);
                    if *only_lead {
                        // Nothing is left of the row.
                        grouped.insert(*seq);
                    }
                    finished = Some(lead.clone());
                }
                Brief::Card { answered, .. } => {
                    if let Some(times) = row.times {
                        if *answered {
                            waited += times.changed_ms.saturating_sub(times.started_ms);
                        } else {
                            waiting_since = Some(times.started_ms);
                        }
                    }
                }
                Brief::Stopped { failed: bad } => failed = Some(*bad),
                Brief::Reconnected => failed = Some(false),
                Brief::Start
                | Brief::Notice
                | Brief::Narration(_)
                | Brief::Answer { .. }
                | Brief::Note
                | Brief::Other => {}
            }
        }
        alerts.extend(warned.failed());
        let file_count = u32::try_from(files.len()).unwrap_or(u32::MAX);
        files.truncate(MAX_FACTS);
        let mut checks = turn_facts::shown(&checks);
        if checks.len() > MAX_FACTS {
            checks.drain(..checks.len() - MAX_FACTS);
        }
        if entries.len() > MAX_ENTRIES {
            entries.drain(..entries.len() - MAX_ENTRIES);
        }
        let phase = match (now, failed) {
            (Some(now), _) if now.waiting => TurnPhase::Waiting,
            (Some(_), _) => TurnPhase::Working,
            (None, None) => TurnPhase::Finished,
            (None, Some(false)) => TurnPhase::Stopped,
            (None, Some(true)) => TurnPhase::Failed,
        };
        let mut from_lead = finished.is_some();
        // A finished turn doesn't end with what the agent was about to do.
        let (lead, says_open) = finished.unzip();
        let is_over = now.is_none();
        let words = (lead_row.zip(lead.clone())).filter(|_| is_over);
        narration = match phase {
            TurnPhase::Finished => lead,
            _ => lead.or(narration),
        };
        let open = phase == TurnPhase::Finished
            && (says_open == Some(true)
                || steps
                    .iter()
                    .any(|step| step.state != ActivityStepState::Done)
                || checks.iter().any(|check| check.passed == Some(false))
                || !alerts.is_empty());
        let mut thinking = None;
        if let Some(now) = now {
            if calls > 0
                && let Some(text) = streaming_parts(now.streaming).0
            {
                narration = Some(said::sentence(text));
                from_lead = streaming_lead(now.streaming).is_some();
            }
            thinking = Some(now.thinking.trim()).filter(|text| !text.is_empty());
        }
        let nowhere = Places::default();
        let shown = |text: &str| said::blocks(text, &nowhere);
        let said = narration.as_deref().map(|text| {
            if from_lead {
                shown(text)
            } else {
                said::note(text)
            }
        });
        let said = said.unwrap_or_default();
        // A summary's lines stay lines: Markdown would join them.
        let thought = thinking
            .map(|text| shown(&text.replace('\n', "  \n")))
            .unwrap_or_default();
        let plain = |blocks: &[MdBlock]| {
            let text = said::plain(blocks);
            (!text.trim().is_empty()).then(|| text.trim().to_owned())
        };
        Some((
            TurnActivity {
                phase,
                panel,
                steps,
                entries,
                calls: u32::try_from(calls).unwrap_or(u32::MAX),
                files: file_count,
                narration: plain(&said),
                thinking: plain(&thought),
                started_ms: started,
                stopped_ms: match phase {
                    TurnPhase::Working => None,
                    TurnPhase::Waiting => waiting_since,
                    _ => ended,
                },
                waited_ms: waited,
                first: self.rows.first().map_or(0, |(seq, _)| *seq),
                below,
                changes: files,
                checks,
                commands,
                alerts,
                warned: warned.ran(),
                memories,
                stuck: now
                    .filter(|_| phase == TurnPhase::Working)
                    .and_then(|now| now.stuck.cloned()),
                has_details: !details.is_empty(),
                said,
                thought,
                open,
            },
            Rows {
                grouped,
                details,
                lead: lead_row,
                words,
            },
        ))
    }
}

fn is_sentence(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty() && is_up_to(text, MAX_SENTENCE) && !text.contains('\n')
}

/// A reply's words for the box, and the answer without them, which is empty
/// when they are all there is.
pub(crate) fn split_lead(text: &str) -> Option<(&str, &str)> {
    lead(text).map(|lead| (lead.said, lead.rest))
}

/// Streaming text of a turn with calls: what the panel shows of it, and
/// what the chat does.
fn streaming_parts(text: &str) -> (Option<&str>, &str) {
    match streaming_lead(text) {
        Some(lead) => (Some(lead.said).filter(|said| !said.is_empty()), lead.rest),
        None if is_sentence(text) => (Some(text.trim()), ""),
        None => (None, text),
    }
}

/// Adds an edit to its file. A renamed file stays the one file it was,
/// whether it was edited before the rename or after it.
fn count<'a>(files: &mut Vec<FileChange>, names: &mut BTreeMap<&'a str, usize>, edit: &'a Counted) {
    let sum = |old: Option<u32>, new: Option<u32>| Some(old?.saturating_add(new?));
    let (added, removed) = edit.lines.unzip();
    let index = match names.get(edit.path.as_str()) {
        Some(index) => {
            let file = &mut files[*index];
            file.added = sum(file.added, added);
            file.removed = sum(file.removed, removed);
            *index
        }
        None => {
            files.push(FileChange {
                path: edit.path.clone(),
                added,
                removed,
            });
            files.len() - 1
        }
    };
    names.insert(&edit.path, index);
    if let Some(moved) = &edit.moved {
        names.insert(moved, index);
        files[index].path.clone_from(moved);
    }
}

/// The reply ends with a question, before the box's words or in them.
fn asks(text: &str) -> bool {
    let ends = |part: &str| {
        part.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '_' | ')' | '"'))
            .ends_with(['?', '？', '؟'])
    };
    ends(text) || lead(text).is_some_and(|lead| ends(lead.rest))
}

fn digest(json: &str) -> Digest {
    Digest {
        brief: serde_json::from_str::<Row>(json).map_or(Brief::Other, brief),
        times: RowTimes::read(json),
    }
}

fn brief(row: Row) -> Brief {
    match row {
        Row::User { .. } | Row::Command { .. } | Row::Marker(Marker::Autonomous(_)) => Brief::Start,
        Row::Marker(Marker::Notice(_)) => Brief::Notice,
        // An interrupted answer (no item) and longer text stay rows.
        Row::Assistant {
            item,
            text,
            commentary: true,
            ..
        } if !item.is_empty() && is_sentence(&text) => Brief::Narration(text.trim().to_owned()),
        Row::Assistant {
            item,
            text,
            suggestions,
            ..
        } => Brief::Answer {
            suggestions: if asks(&text) { Vec::new() } else { suggestions },
            lead: lead(&text).map(|lead| (said::sentence(lead.said), lead.open)),
            only_lead: lead(&text).is_some_and(|lead| lead.rest.is_empty()),
            sentence: (!item.is_empty() && is_sentence(&text)).then(|| text.trim().to_owned()),
        },
        Row::Tool { name, input, .. } if name == PLAN_TOOL && input["steps"].is_array() => {
            let steps: Vec<PlanStep> =
                serde_json::from_value(input["steps"].clone()).unwrap_or_default();
            Brief::Plan(
                steps
                    .into_iter()
                    .map(|step| ActivityStep {
                        text: said::unmarked(&step.text),
                        state: match step.status {
                            StepStatus::Pending => ActivityStepState::Pending,
                            StepStatus::InProgress => ActivityStepState::Active,
                            StepStatus::Completed => ActivityStepState::Done,
                        },
                    })
                    .collect(),
            )
        }
        Row::Tool {
            name,
            input,
            state,
            output,
            warnings,
            flagged,
            ..
        } => {
            let kind = kind(&name);
            let state = ToolRowState::of(&state, &output);
            let detail = match kind {
                ActivityKind::Edit if state != ToolRowState::Failed => small_edit(&input),
                ActivityKind::Read | ActivityKind::Search | ActivityKind::Web => {
                    lines(output.lines().take(MAX_LINES))
                }
                // The end of a command's output says how it went.
                _ => {
                    let all: Vec<&str> = output.trim_end().lines().collect();
                    lines(all[all.len().saturating_sub(MAX_LINES)..].iter().copied())
                }
            };
            let files = call_files(&name, &input, state == ToolRowState::Succeeded);
            let changed = changed_paths(&input, false);
            let (text, counted): (_, Vec<Counted>) = if kind == ActivityKind::Edit
                && !changed.is_empty()
            {
                let edits = input["changes"].as_array().into_iter().flatten();
                let counted = changed
                    .into_iter()
                    .zip(files.iter().cloned())
                    .zip(edits.filter(|edit| edit["path"].as_str().is_some_and(|p| !p.is_empty())))
                    .map(|((path, to), edit)| Counted {
                        moved: Some(to).filter(|to| *to != path),
                        path,
                        lines: turn_facts::codex_lines(edit),
                    })
                    .collect();
                (files.join(", "), counted)
            } else {
                let counted = files
                    .iter()
                    .map(|path| Counted {
                        path: path.clone(),
                        moved: None,
                        lines: turn_facts::claude_lines(&name, &input, &output),
                    })
                    .collect();
                (one_line(&name, &input), counted)
            };
            let result = (state == ToolRowState::Succeeded)
                .then(|| result(kind, &output, &counted))
                .flatten();
            let checks = match state {
                _ if kind != ActivityKind::Terminal => Vec::new(),
                ToolRowState::Succeeded => {
                    turn_facts::checks(&input, (!turn_facts::runs_on(&output)).then_some(true))
                }
                ToolRowState::Failed if turn_facts::went_nowhere(&output) => Vec::new(),
                ToolRowState::Failed => turn_facts::checks(&input, Some(false)),
                // Not over, or it never ran.
                _ => Vec::new(),
            };
            let memory = is_memory_call(&name, &input);
            let proposal = is_configuration_proposal_call(&name, &input)
                .then(|| output.trim().parse().ok())
                .flatten();
            Brief::Call(Box::new(Call {
                kind,
                proposal,
                text,
                files,
                counted,
                state,
                detail,
                result,
                visible: !warnings.is_empty() || flagged.is_some() || memory,
                warnings,
                flagged,
                checks,
                moved_to: Some(())
                    .filter(|()| kind == ActivityKind::Terminal)
                    .filter(|()| !turn_facts::runs_on(&output))
                    .and_then(|()| turn_facts::moves_to(&input)),
                worked_in: match kind {
                    ActivityKind::Terminal => turn_facts::worked_in(&input),
                    _ => Vec::new(),
                },
                went_back: kind == ActivityKind::Terminal && turn_facts::went_back(&output),
                remembers: is_memory_write(&name, &input),
                name,
            }))
        }
        Row::Card { answered, kind, .. } => Brief::Card {
            answered,
            remembers: matches!(
                &kind,
                aitvaras_agents::RequestKind::Approval { tool, input } if is_memory_write(tool, input)
            ),
        },
        Row::Marker(Marker::Reconnected) => Brief::Reconnected,
        Row::Marker(Marker::Stopped(outcome)) => Brief::Stopped {
            failed: matches!(outcome, TurnOutcome::Failed(_)),
        },
        Row::Marker(Marker::Compacted(_) | Marker::Overlap(_) | Marker::CaughtUp { .. }) => {
            Brief::Note
        }
        Row::Marker(_) | Row::Conversation { .. } => Brief::Other,
    }
}

/// A plan's steps as lines, for its row in the details.
pub(crate) fn plan_lines(tool: &str, input: &Value) -> Option<String> {
    if tool != PLAN_TOOL {
        return None;
    }
    let steps: Vec<PlanStep> = serde_json::from_value(input["steps"].clone()).ok()?;
    let lines: Vec<String> = steps
        .iter()
        .map(|step| {
            let mark = match step.status {
                StepStatus::Completed => "✓",
                StepStatus::InProgress | StepStatus::Pending => "○",
            };
            format!("{mark} {}", step.text)
        })
        .collect();
    Some(lines.join("\n"))
}

fn kind(tool: &str) -> ActivityKind {
    if aitvaras_model::is_open_page(tool) || aitvaras_model::is_web_search(tool) {
        return ActivityKind::Web;
    }
    if aitvaras_model::is_run_with_hosts(tool)
        || aitvaras_model::is_run_with_ports(tool)
        || aitvaras_model::is_running_servers(tool)
    {
        return ActivityKind::Terminal;
    }
    match tool.to_ascii_lowercase().as_str() {
        "bash" | "shell" | "bashoutput" | "killshell" | aitvaras_chat::plain::SETUP_TOOL => {
            ActivityKind::Terminal
        }
        "read" | "notebookread" => ActivityKind::Read,
        "grep" | "glob" | "ls" | "toolsearch" => ActivityKind::Search,
        "edit" | "multiedit" | "write" | "notebookedit" => ActivityKind::Edit,
        "webfetch" | "websearch" | "web_search" => ActivityKind::Web,
        _ => ActivityKind::Other,
    }
}

/// What came of a call, if its output says so in a few words.
fn result(kind: ActivityKind, output: &str, edits: &[Counted]) -> Option<String> {
    let count = |number: usize, what: &str| match number {
        0 => format!("no {what}s"),
        1 => format!("1 {what}"),
        _ => format!("{number} {what}s"),
    };
    let mut said = output.lines().map(str::trim).filter(|l| !l.is_empty());
    match kind {
        ActivityKind::Search => {
            let first = said.next()?;
            if first.starts_with("No ") {
                return Some(count(0, "result"));
            }
            // Claude Code's Grep counts itself.
            if let Some(found) = first.strip_prefix("Found ") {
                return Some(found.chars().take(MAX_LINE).collect());
            }
            Some(count(1 + said.count(), "result"))
        }
        // Claude Code lists what it found as JSON.
        ActivityKind::Web => {
            let links = output.split_once("Links: [")?.1;
            Some(count(
                links.lines().next()?.matches("\"url\":").count(),
                "result",
            ))
        }
        ActivityKind::Read => (!output.is_empty()).then(|| count(output.lines().count(), "line")),
        ActivityKind::Terminal => said.next_back().map(|l| l.chars().take(MAX_LINE).collect()),
        ActivityKind::Edit => {
            let (mut added, mut removed) = (0, 0);
            for edit in edits {
                let (more, fewer) = edit.lines?;
                added += more;
                removed += fewer;
            }
            (!edits.is_empty()).then(|| format!("+{added} \u{2212}{removed}"))
        }
        ActivityKind::Narration | ActivityKind::Other => None,
    }
}

/// The file a Read or a Claude edit names.
fn named_path(input: &Value) -> Option<String> {
    ["file_path", "path", "notebook_path"]
        .iter()
        .find_map(|key| input[*key].as_str())
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
}

/// The files a Read or an edit names, as the call has them: the row's
/// line collapses spaces and is cut. A call that names none has no file.
/// `done`: the call succeeded, so a file it renamed has its new name.
pub(crate) fn call_files(tool: &str, input: &Value, done: bool) -> Vec<String> {
    match kind(tool) {
        ActivityKind::Edit => {
            let paths = changed_paths(input, done);
            if paths.is_empty() {
                named_path(input).into_iter().collect()
            } else {
                paths
            }
        }
        ActivityKind::Read => named_path(input).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// The files in a Codex edit. With `renamed`, a file the edit renames is
/// where it is afterwards: under its new name (`move_path`, in either
/// spelling and place). A rename that didn't happen leaves the old name.
fn changed_paths(input: &Value, renamed: bool) -> Vec<String> {
    input["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|change| {
            let moved = [
                &change["move_path"],
                &change["movePath"],
                &change["kind"]["move_path"],
                &change["kind"]["movePath"],
            ];
            moved
                .into_iter()
                .filter(|_| renamed)
                .chain([&change["path"]])
                .find_map(|path| path.as_str().filter(|path| !path.is_empty()))
                .map(str::to_owned)
        })
        .collect()
}

/// The changed lines of an edit of at most six lines.
fn small_edit(input: &Value) -> String {
    let side = |key: &str, mark: char| -> Vec<String> {
        input[key]
            .as_str()
            .into_iter()
            .flat_map(str::lines)
            .map(|line| format!("{mark} {line}"))
            .collect()
    };
    let mut all = side("old_string", '-');
    all.extend(side("new_string", '+'));
    if all.len() > 6 {
        return String::new();
    }
    lines(all.iter().map(String::as_str))
}

fn lines<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    let cut: Vec<String> = lines
        .map(|line| line.chars().take(MAX_LINE).collect())
        .collect();
    cut.join("\n")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user() -> Value {
        json!({"row": "user", "input": uuid::Uuid::nil(), "text": "Go", "accepted": true})
    }

    fn tool(name: &str, state: &str, command: &str) -> Value {
        json!({"row": "tool", "call": command, "name": name, "input": {"command": command},
            "state": state, "output": "one\ntwo"})
    }

    fn said(text: &str, commentary: bool) -> Value {
        json!({"row": "assistant", "item": "m", "text": text, "commentary": commentary})
    }

    fn at(mut row: Value, started: u64, changed: u64) -> Value {
        row["at"] = json!([started, changed]);
        row
    }

    fn stored(rows: &[Value]) -> Vec<StoredRow> {
        rows.iter()
            .enumerate()
            .map(|(index, row)| StoredRow {
                seq: index as u64 + 1,
                rev: 1,
                json: row.to_string(),
            })
            .collect()
    }

    fn pick(rows: &[StoredRow], first: u64, last: u64) -> Vec<StoredRow> {
        rows.iter()
            .filter(|row| (first..=last).contains(&row.seq))
            .cloned()
            .collect()
    }

    fn load(turns: &mut Turns, rows: &[StoredRow], window: Range, rev: u64) {
        turns
            .load(
                Some(window),
                rev,
                rows.len() as u64,
                |first, last| Ok(pick(rows, first, last)),
                |since, first, last| {
                    Ok(pick(rows, first, last)
                        .into_iter()
                        .filter(|row| row.rev > since)
                        .collect())
                },
            )
            .unwrap();
    }

    /// Pictures an answer names are looked for there. Claude's shell stays
    /// where a command that went well left it.
    #[test]
    fn the_folders_commands_ran_in_are_known() {
        let worked = |rows: &[Value], seq: u64| {
            let rows = stored(rows);
            let mut turns = Turns::default();
            load(&mut turns, &rows, (1, rows.len() as u64), 1);
            turns.worked_in(seq)
        };
        let ok = |command: &str| tool("Bash", "succeeded", command);
        let failed = tool("Bash", "failed", "cd site && make");
        let mut denied = tool("Bash", "failed", "cd site && make");
        denied["state"] = json!({"denied": {"reason": "no"}});
        let waits = tool("Bash", "waiting_for_approval", "cd site && make");
        assert_eq!(
            worked(&[user(), failed, ok("cd docs && make shots")], 4),
            ["docs", "site"]
        );
        assert_eq!(
            worked(&[user(), ok("cd site"), ok("make shots")], 4),
            ["site"]
        );
        assert_eq!(
            worked(
                &[
                    user(),
                    ok("cd site"),
                    ok("cd out && ls && cd .."),
                    ok("make")
                ],
                5
            ),
            ["site", "site/out"]
        );
        for never_ran in [denied, waits] {
            let rows = [user(), never_ran, ok("cd docs && ls")];
            assert_eq!(stored(&rows).len(), 3);
            assert_eq!(worked(&rows, 4), ["docs"]);
        }
        // An answer knows what ran before it, in its own turn.
        let rows = [
            user(),
            ok("cd a"),
            said("Look", true),
            ok("cd /b"),
            user(),
            ok("ls"),
        ];
        assert_eq!(worked(&rows, 3), ["a"]);
        assert_eq!(worked(&rows, 5), Vec::<String>::new());
    }

    static NONE: BTreeSet<u64> = BTreeSet::new();

    fn now(active: bool, total: u64) -> Now<'static> {
        Now {
            active,
            waiting: false,
            streaming: "",
            thinking: "",
            reviewing: &[],
            turned_down: &NONE,
            stuck: None,
            total,
            files_here: true,
            asks: false,
            places: None,
        }
    }

    fn place(rows: &[Value], active: bool) -> BTreeMap<u64, Placement> {
        let rows = stored(rows);
        let total = rows.len() as u64;
        let mut turns = Turns::default();
        load(&mut turns, &rows, (1, total), 1);
        turns.place(Some((1, total)), &now(active, total))
    }

    fn grouped(placed: &BTreeMap<u64, Placement>) -> Vec<u64> {
        placed
            .iter()
            .filter(|(_, place)| place.grouped)
            .map(|(seq, _)| *seq)
            .collect()
    }

    #[test]
    fn calls_and_narration_go_into_the_panel_on_the_message() {
        let placed = place(
            &[
                user(),
                said("Reading the test.", true),
                tool("Read", "succeeded", "a.rs"),
                tool("Bash", "failed", "make test"),
                said("It waits now.\n\nIn short: fixed the test.", false),
            ],
            false,
        );
        assert_eq!(grouped(&placed), [2, 3, 4]);
        let panel = placed[&1].activity.as_ref().unwrap();
        assert_eq!(panel.phase, TurnPhase::Finished);
        assert!(panel.panel);
        assert_eq!((panel.calls, panel.entries.len()), (2, 3));
        assert_eq!(panel.narration.as_deref(), Some("Fixed the test."));
        assert!(panel.open, "the last test run failed");
        assert_eq!(panel.below, 5, "the box is the last thing");
        assert!(placed[&5].lead_in_panel);
        assert_eq!(panel.entries[2].detail, "one\ntwo");
    }

    /// Between actions the panel tells what the last ones brought.
    #[test]
    fn recent_calls_say_what_came_of_them() {
        let call = |name: &str, input: Value, output: &str| {
            let mut row = tool(name, "succeeded", "x");
            row["input"] = input;
            row["output"] = json!(output);
            row
        };
        let result = |row: Value| {
            let placed = place(&[user(), said("Go.", true), row], true);
            placed[&1].activity.as_ref().unwrap().entries[1]
                .result
                .clone()
        };
        let web = "Web search results for query: \"tomatoes\"\n\nLinks: [{\"title\":\"A\",\"url\":\"https://a.example\"},{\"title\":\"B\",\"url\":\"https://b.example\"}]\n\nSee \"url\": there.";
        let query = json!({ "query": "tomatoes" });
        let edit = json!({ "file_path": "a.rs", "old_string": "a", "new_string": "b\nc" });
        for (row, expected) in [
            (call("WebSearch", query.clone(), web), Some("2 results")),
            (call("web_search", query, ""), None),
            (
                call("Grep", json!({}), "Found 12 files\na.rs"),
                Some("12 files"),
            ),
            (
                call("Grep", json!({}), "a.rs:1:x\nb.rs:2:x\n"),
                Some("2 results"),
            ),
            (
                call("Glob", json!({}), "No files found"),
                Some("no results"),
            ),
            (
                call("Read", json!({ "file_path": "a.rs" }), "1\tone"),
                Some("1 line"),
            ),
            (
                call("Bash", json!({}), "a\n10 passed\n\n"),
                Some("10 passed"),
            ),
            (call("Bash", json!({}), ""), None),
            (call("Edit", edit, "ok"), Some("+2 \u{2212}1")),
            (call("mcp__x__y", json!({}), "{}"), None),
            (tool("Bash", "failed", "make"), None),
            (tool("Bash", "running", "make"), None),
        ] {
            assert_eq!(result(row.clone()).as_deref(), expected, "{row}");
        }
    }

    #[test]
    fn a_reasoning_summary_reads_without_its_marks() {
        let rows = stored(&[
            user(),
            tool("Read", "succeeded", "a"),
            tool("Read", "succeeded", "b"),
        ]);
        let mut turns = Turns::default();
        load(&mut turns, &rows, (1, 3), 1);
        let thinking = |text| {
            let now = Now {
                thinking: text,
                ..now(true, 3)
            };
            let placed = turns.place(Some((1, 3)), &now);
            placed[&1].activity.as_ref().unwrap().thinking.clone()
        };
        assert_eq!(
            thinking("**Reading**\n**Checking**").as_deref(),
            Some("Reading\nChecking")
        );
        assert_eq!(thinking("\n** **"), None);
    }

    /// Claude doesn't mark its progress sentences.
    #[test]
    fn a_sentence_before_a_later_call_is_narration() {
        let rows = [
            user(),
            said("Reading the test.", false),
            tool("Read", "succeeded", "a.rs"),
            said("It waits too briefly.", false),
            tool("Edit", "succeeded", "a.rs"),
            said("It's fixed.", false),
        ];
        let placed = place(&rows, false);
        assert_eq!(grouped(&placed), [2, 3, 4, 5]);
        let panel = placed[&1].activity.as_ref().unwrap();
        assert_eq!(panel.narration, None, "it isn't what the turn ended with");
        assert_eq!(panel.entries.len(), 4);
        // Until the turn ends, the last one may be narration too.
        let placed = place(&rows, true);
        assert_eq!(grouped(&placed), [2, 3, 4, 5, 6]);
        let panel = placed[&1].activity.as_ref().unwrap();
        assert_eq!(panel.narration.as_deref(), Some("It's fixed."));
        // Not while the agent waits for the user to read it.
        let stored = stored(&rows);
        let mut turns = Turns::default();
        load(&mut turns, &stored, (1, 6), 1);
        let mut state = now(true, 6);
        state.waiting = true;
        assert_eq!(grouped(&turns.place(Some((1, 6)), &state)), [2, 3, 4, 5]);
        // Longer text, and an interrupted answer, stay rows.
        let cut = json!({"row": "assistant", "item": "", "text": "Half", "commentary": false});
        let rows = [
            user(),
            said("One.\n\nTwo.", false),
            cut,
            tool("Read", "succeeded", "a.rs"),
        ];
        assert_eq!(grouped(&place(&rows, false)), [4]);
    }

    #[test]
    fn notes_around_one_call_have_a_panel_to_be_found_in() {
        let rows = [
            user(),
            said("Looking.", true),
            tool("Bash", "succeeded", "ls"),
            said("Found it.", true),
        ];
        assert!(place(&rows, false)[&1].activity.as_ref().unwrap().panel);
        assert!(
            !place(&rows[..3], false)[&1]
                .activity
                .as_ref()
                .unwrap()
                .panel
        );
    }

    #[test]
    fn codex_edits_name_and_count_their_files() {
        let edit = |paths: &[&str]| {
            let changes: Vec<Value> = paths
                .iter()
                .map(|path| json!({"path": path, "diff": "+x"}))
                .collect();
            json!({"row": "tool", "call": "c", "name": "edit", "input": {"changes": changes},
                "state": "succeeded", "output": ""})
        };
        let rows = [user(), edit(&["a.rs", "b.rs"]), edit(&["a.rs"])];
        let panel = place(&rows, false)[&1].activity.clone().unwrap();
        assert_eq!(panel.files, 2);
        assert_eq!(panel.entries[0].text, "a.rs, b.rs");
        assert_eq!(panel.entries[0].files, ["a.rs", "b.rs"]);
    }

    /// #402: a file Codex renames is under its new name afterwards, however
    /// the edit spells the rename; that name is the one to preview.
    #[test]
    fn a_renamed_file_is_named_by_its_new_name() {
        let edit = |change: Value| {
            json!({"row": "tool", "call": "c", "name": "edit", "input": {"changes": [change]},
                "state": "succeeded", "output": ""})
        };
        let rows = [
            user(),
            edit(json!({"path": "old.rs", "kind": {"type": "update", "move_path": "new.rs"}})),
            edit(json!({"path": "old.rs", "kind": {"type": "update", "movePath": "new.rs"}})),
            edit(json!({"path": "old.rs", "move_path": "new.rs"})),
            edit(json!({"path": "old.rs", "movePath": "new.rs"})),
            edit(json!({"path": "kept.rs", "kind": {"type": "update", "move_path": null}})),
            edit(json!({"path": "kept.rs", "kind": {"type": "update", "move_path": ""}})),
        ];
        let panel = place(&rows, false)[&1].activity.clone().unwrap();
        let files: Vec<&[String]> = panel.entries.iter().map(|e| e.files.as_slice()).collect();
        for renamed in &files[..4] {
            assert_eq!(*renamed, ["new.rs"]);
        }
        assert_eq!(panel.entries[0].text, "new.rs");
        assert_eq!(files[4], ["kept.rs"]);
        assert_eq!(files[5], ["kept.rs"]);
        assert_eq!(panel.files, 2, "old.rs and kept.rs: a rename adds no file");

        // One file, whether it is edited before its rename or after it.
        let renames = edit(json!({"path": "old.rs", "kind": {"move_path": "new.rs"}}));
        let edits = |path: &str| edit(json!({"path": path, "diff": "+x"}));
        for rows in [
            [user(), edits("old.rs"), renames.clone(), edits("new.rs")],
            [user(), renames.clone(), edits("new.rs"), edits("new.rs")],
        ] {
            let panel = place(&rows, false)[&1].activity.clone().unwrap();
            assert_eq!(panel.files, 1);
        }

        // A rename that was denied or failed didn't happen: the old name.
        let rename = json!({"changes": [{"path": "old.rs", "kind": {"move_path": "new.rs"}}]});
        for state in [
            json!({"denied": {"reason": "no"}}),
            json!("failed"),
            json!("running"),
        ] {
            let rows = [
                user(),
                tool("Bash", "succeeded", "ls"),
                tool("Bash", "succeeded", "pwd"),
                json!({"row": "tool", "call": "c", "name": "edit", "input": rename,
                    "state": state, "output": ""}),
            ];
            let panel = place(&rows, state == "running")[&1]
                .activity
                .clone()
                .unwrap();
            let entry = panel.entries.last().unwrap();
            assert_eq!(entry.name, "edit");
            assert_eq!(entry.files, ["old.rs"], "{state}");
            assert_eq!(entry.text, "old.rs", "{state}");
        }

        // Another tool whose input happens to have `changes` keeps its line.
        let other = json!({"row": "tool", "call": "m", "name": "mcp__x__apply", "state": "succeeded",
            "output": "", "input": {"changes": [{"path": "a.md"}]}});
        let panel = place(&[user(), other, tool("Bash", "succeeded", "ls")], false)[&1]
            .activity
            .clone()
            .unwrap();
        assert!(panel.entries[0].files.is_empty());
        assert!(!panel.entries[0].text.is_empty(), "its line stays");
    }

    /// #403: where the chat's files aren't, the entries keep their text
    /// and name no file.
    #[test]
    fn entries_name_no_file_where_the_files_arent() {
        let rows = stored(&[
            user(),
            json!({"row": "tool", "call": "c", "name": "Read", "input": {"file_path": "a.rs"},
                "state": "succeeded", "output": ""}),
            tool("Bash", "succeeded", "ls"),
        ]);
        let mut turns = Turns::default();
        load(&mut turns, &rows, (1, 3), 1);
        let mut elsewhere = now(false, 3);
        elsewhere.files_here = false;
        let panel = turns.place(Some((1, 3)), &elsewhere)[&1]
            .activity
            .clone()
            .unwrap();
        assert!(panel.entries[0].files.is_empty());
        assert_eq!(panel.entries[0].text, "a.rs");
    }

    /// A name with ", " in it stays one file (#354), whoever edits it.
    #[test]
    fn a_file_name_with_a_comma_is_one_file() {
        let name = "docs/notes, old.md";
        let file = |tool: &str, path: &str| {
            json!({"row": "tool", "call": path, "name": tool, "input": {"file_path": path},
                "state": "succeeded", "output": ""})
        };
        let codex = json!({"row": "tool", "call": "c", "name": "edit", "state": "succeeded",
            "output": "", "input": {"changes": [{"path": name, "diff": "+x"}, {"path": "b.rs", "diff": "+x"}]}});
        let rows = [
            user(),
            file("Edit", name),
            file("Read", name),
            codex,
            tool("Bash", "succeeded", "ls a, b"),
            json!({"row": "tool", "call": "n", "name": "Read", "input": {}, "state": "succeeded", "output": ""}),
            file("Read", "a  b, c.md"),
            json!({"row": "tool", "call": "nb", "name": "NotebookEdit", "state": "succeeded",
                "output": "", "input": {"notebook_path": "a, b.ipynb"}}),
            file("Read", ""),
        ];
        let panel = place(&rows, false)[&1].activity.clone().unwrap();
        let files: Vec<&[String]> = panel.entries.iter().map(|e| e.files.as_slice()).collect();
        assert_eq!(files[0], [name]);
        assert_eq!(files[1], [name]);
        assert_eq!(files[2], [name, "b.rs"]);
        assert!(files[3].is_empty(), "a command names no file");
        assert!(files[4].is_empty(), "a Read without a path");
        assert_eq!(files[5], ["a  b, c.md"], "the path itself, not the line");
        assert_eq!(panel.entries[5].text, "a b, c.md");
        assert_eq!(files[6], ["a, b.ipynb"], "a notebook is a file too");
        assert!(files[7].is_empty(), "an empty path is none");
        assert_eq!(panel.files, 3, "the Reads don't count as edits");
    }

    /// A peer from before entries had files sends none.
    #[test]
    fn an_entry_without_files_has_none() {
        let entry: ActivityEntry = serde_json::from_value(json!({
            "seq": 1, "at": null, "kind": "edit", "name": "Edit", "text": "a.rs",
            "state": "succeeded", "detail": ""
        }))
        .unwrap();
        assert!(entry.files.is_empty());
        assert_eq!(entry.text, "a.rs");
    }

    #[test]
    fn a_small_turn_has_no_panel() {
        // Only an answer: nothing.
        assert!(place(&[user(), said("Hi", false)], false).is_empty());
        // Running without a call yet: the pill.
        let placed = place(&[user()], true);
        assert!(!placed[&1].activity.as_ref().unwrap().panel);
        // One call: the pill, and a failed one stays visible.
        assert_eq!(
            grouped(&place(&[user(), tool("Bash", "succeeded", "ls")], false)),
            [2]
        );
        assert!(grouped(&place(&[user(), tool("Bash", "failed", "ls")], false)).is_empty());
    }

    #[test]
    fn warned_and_memory_calls_and_interrupted_answers_stay_rows() {
        let mut risky = tool("Bash", "succeeded", "rm -rf target");
        risky["warnings"] = json!(["deletes_files"]);
        let memory = tool("mcp__aitvaras__aitvaras_memory_save", "succeeded", "");
        let rows = [
            user(),
            tool("Bash", "succeeded", "ls"),
            risky,
            memory,
            json!({"row": "assistant", "item": "", "text": "Half an ans", "commentary": true}),
            said("A longer look:\n\n- one\n- two", true),
            json!({"row": "nonsense"}),
        ];
        let read: Row = serde_json::from_value(rows[2].clone()).unwrap();
        assert!(
            matches!(read, Row::Tool { warnings, .. } if !warnings.is_empty()),
            "the sample has a known warning"
        );
        assert_eq!(grouped(&place(&rows, false)), [2]);
    }

    #[test]
    fn a_call_the_reviewer_would_have_stopped_stays_a_row() {
        // It has no warning, so the reviewer's note is its only mark (D33).
        let mut flagged = tool("Bash", "succeeded", "scp app.db other:");
        flagged["flagged"] = json!("Copies the database to another host");
        let rows = [user(), tool("Bash", "succeeded", "ls"), flagged];
        assert_eq!(grouped(&place(&rows, false)), [2]);
        assert_eq!(grouped(&place(&rows, true)), [2]);
    }

    #[test]
    fn the_timer_leaves_out_waiting() {
        let card = |answered| {
            json!({"row": "card", "request": "r", "call": null, "answered": answered,
                "kind": {"approval": {"tool": "Bash", "input": {}}}})
        };
        let mut rows = vec![
            at(user(), 1_000, 1_000),
            at(tool("Bash", "succeeded", "ls"), 3_000, 4_000),
            at(card(true), 5_000, 9_000),
            at(tool("Bash", "succeeded", "ls"), 9_000, 10_000),
        ];
        let panel = place(&rows, false)[&1].activity.clone().unwrap();
        assert_eq!(panel.started_ms, Some(1_000));
        assert_eq!(panel.stopped_ms, Some(10_000));
        assert_eq!(panel.waited_ms, 4_000);
        assert_eq!(panel.entries[0].at, Some(2));

        rows.push(at(card(false), 12_000, 12_000));
        let rows = stored(&rows);
        let mut turns = Turns::default();
        load(&mut turns, &rows, (1, 5), 1);
        let mut state = now(true, 5);
        state.waiting = true;
        let panel = turns.place(Some((1, 5)), &state)[&1]
            .activity
            .clone()
            .unwrap();
        assert_eq!(panel.phase, TurnPhase::Waiting);
        assert_eq!(panel.stopped_ms, Some(12_000));

        // Rows from before times were kept: no timer, never a wrong one.
        let panel = place(&[user(), tool("Bash", "succeeded", "ls")], false)[&1]
            .activity
            .clone()
            .unwrap();
        assert_eq!((panel.started_ms, panel.entries[0].at), (None, None));
    }

    #[test]
    fn the_newest_plan_is_the_step_list() {
        let plan = |status: &str| {
            json!({"row": "tool", "call": "plan", "name": PLAN_TOOL, "state": "succeeded", "output": "",
                "input": {"steps": [{"text": "Read", "status": status}]}})
        };
        let placed = place(&[user(), plan("in_progress"), plan("completed")], true);
        let panel = placed[&1].activity.as_ref().unwrap();
        assert!(panel.panel);
        assert_eq!(panel.calls, 0);
        assert_eq!(panel.steps[0].state, ActivityStepState::Done);
        // The panel has the steps while it runs; then the details do.
        assert_eq!(details(&placed), Vec::<u64>::new());
        let placed = place(&[user(), plan("completed")], false);
        assert_eq!(details(&placed), [2]);
        let input = plan("completed")["input"].clone();
        assert_eq!(plan_lines(PLAN_TOOL, &input).unwrap(), "✓ Read");
        assert_eq!(plan_lines("Bash", &input), None);
        assert_eq!(plan_lines(PLAN_TOOL, &json!({"steps": ["?"]})), None);
        // A plan that can't be read is no plan.
        let bad = json!({"row": "tool", "call": "plan", "name": PLAN_TOOL, "state": "succeeded",
            "output": "", "input": {"steps": ["?"]}});
        assert!(!place(&[user(), bad], false).contains_key(&1));
    }

    #[test]
    fn a_window_inside_a_long_turn_still_has_its_panel() {
        let mut rows = vec![user()];
        rows.extend((0..400).map(|n| tool("Bash", "succeeded", &format!("step {n}"))));
        let rows = stored(&rows);
        let mut turns = Turns::default();
        load(&mut turns, &rows, (300, 401), 1);
        let placed = turns.place(Some((300, 401)), &now(true, 401));
        let panel = placed[&300].activity.as_ref().unwrap();
        assert_eq!(panel.calls, 400);
        assert_eq!(panel.entries.len(), MAX_ENTRIES);
        assert!(placed[&300].grouped);
        assert_eq!(placed.values().filter(|p| p.activity.is_some()).count(), 1);

        // A window that ends inside the turn knows the rest of it.
        let mut turns = Turns::default();
        load(&mut turns, &rows, (1, 50), 1);
        let placed = turns.place(Some((1, 50)), &now(true, 401));
        assert_eq!(placed[&1].activity.as_ref().unwrap().calls, 400);
    }

    #[test]
    fn changed_and_new_rows_update_what_is_held() {
        let mut rows = stored(&[
            user(),
            tool("Bash", "running", "ls"),
            tool("Bash", "running", "pwd"),
        ]);
        let mut turns = Turns::default();
        load(&mut turns, &rows, (1, 3), 1);
        rows[1].json = tool("Bash", "failed", "ls").to_string();
        rows[1].rev = 2;
        rows.push(StoredRow {
            seq: 4,
            rev: 2,
            json: user().to_string(),
        });
        load(&mut turns, &rows, (1, 4), 2);
        let placed = turns.place(Some((1, 4)), &now(true, 4));
        let first = placed[&1].activity.as_ref().unwrap();
        assert_eq!(first.entries[0].state, Some(ToolRowState::Failed));
        // The earlier turn is over; the new message's runs.
        assert_eq!(first.phase, TurnPhase::Finished);
        assert_eq!(
            placed[&4].activity.as_ref().unwrap().phase,
            TurnPhase::Working
        );
        // A chat that got shorter (a mirror replaced) forgets the rest.
        rows.truncate(2);
        load(&mut turns, &rows, (1, 2), 3);
        assert_eq!(turns.rows.len(), 2);
    }

    #[test]
    fn a_short_sentence_between_calls_streams_into_the_panel() {
        let rows = stored(&[user(), tool("Bash", "succeeded", "ls")]);
        let mut turns = Turns::default();
        load(&mut turns, &rows, (1, 2), 1);
        let mut state = now(true, 2);
        state.streaming = "Reading the test";
        assert_eq!(turns.streamed(&state), "");
        let placed = turns.place(Some((1, 2)), &state);
        assert_eq!(
            placed[&1].activity.as_ref().unwrap().narration.as_deref(),
            Some("Reading the test")
        );
        state.streaming = "First paragraph.\n\nSecond";
        assert_eq!(turns.streamed(&state), "First paragraph.\n\nSecond");
        // "In short: …" goes to the panel from its first word on, and never
        // shows in the chat.
        for (text, words) in [
            ("It waits.\n\nIn sh", None),
            ("It waits.\n\nIn short:", None),
            ("It waits.\n\nIn short: fix", Some("Fix")),
            ("It waits.\n\nIn short: fixed `it`.\n\n", Some("Fixed it.")),
        ] {
            state.streaming = text;
            assert_eq!(turns.streamed(&state), "It waits.");
            let placed = turns.place(Some((1, 2)), &state);
            let panel = placed[&1].activity.as_ref().unwrap();
            assert_eq!(panel.narration.as_deref(), words);
        }
        // Without a call yet it is the answer.
        let rows = stored(&[user()]);
        let mut turns = Turns::default();
        load(&mut turns, &rows, (1, 1), 1);
        state.streaming = "Hi";
        state.total = 1;
        assert_eq!(turns.streamed(&state), "Hi");
    }

    fn card(answered: bool) -> Value {
        json!({"row": "card", "request": "r", "answered": answered,
            "kind": {"plan": {"text": "One"}}})
    }

    fn marker(marker: Marker) -> Value {
        serde_json::to_value(Row::Marker(marker)).unwrap()
    }

    fn details(placed: &BTreeMap<u64, Placement>) -> Vec<u64> {
        let all = placed.iter().filter(|(_, place)| place.details);
        all.map(|(seq, _)| *seq).collect()
    }

    /// The panel stays below the work and above whatever needs the user.
    #[test]
    fn all_work_goes_into_the_details_and_the_panel_goes_below_it() {
        let mut warned = tool("Bash", "succeeded", "rm -rf target");
        warned["flagged"] = json!("You asked for a test.");
        let long = "First.\n\nThen a longer message between two calls.";
        let mut rows = vec![
            user(),
            said(long, false),
            warned,
            card(true),
            marker(Marker::Overlap("Another chat edits a.rs too.".into())),
            tool("Read", "succeeded", "a.rs"),
        ];
        let placed = place(&rows, true);
        for seq in [2, 3, 4, 5, 6] {
            assert!(placed[&seq].details, "{seq}");
        }
        assert!(!placed.get(&1).unwrap().details);
        assert_eq!(placed[&1].activity.as_ref().unwrap().below, 6);

        // Cards wait below the panel, also when more calls arrive.
        rows.extend([card(false), tool("Bash", "running", "ls"), card(false)]);
        let placed = place(&rows, true);
        let panel = placed[&1].activity.as_ref().unwrap();
        assert_eq!((panel.first, panel.below), (1, 6));
        assert!(placed[&8].details);
        assert!(!placed.contains_key(&7) && !placed.contains_key(&9));
        // An answered one is part of the work.
        rows[6] = card(true);
        let placed = place(&rows, true);
        assert_eq!(placed[&1].activity.as_ref().unwrap().below, 8);
        assert!(placed[&7].details);

        // The answer and the reason a turn stopped stay in the chat.
        rows[8] = card(true);
        rows.push(said("Finished: it waits.\n\nThe test waits now.", false));
        rows.push(marker(Marker::Stopped(TurnOutcome::Interrupted)));
        let placed = place(&rows, false);
        assert!(!placed[&10].details && placed[&10].lead_in_panel);
        assert!(placed.get(&11).is_none_or(|place| !place.details));
        assert_eq!(placed[&1].activity.as_ref().unwrap().below, 11);
    }

    #[test]
    fn a_card_nobody_can_answer_any_more_is_a_detail() {
        let placed = place(&[user(), tool("Bash", "failed", "ls"), card(false)], false);
        assert_eq!(details(&placed), [2, 3]);
        // A turn that only asked something keeps its record.
        let placed = place(&[user(), card(true), said("Good.", false)], false);
        assert_eq!(details(&placed), [2]);
        assert_eq!(placed[&1].activity.as_ref().unwrap().below, 3);
    }

    /// What is in the box shows once, whatever the turn's size. Older chats
    /// have it at the start of the answer.
    #[test]
    fn a_boxes_words_leave_the_answer_in_every_turn_with_calls() {
        let lead = "Finished: the test waits for the event. It passed 20 times.";
        let shown = "The test waits for the event. It passed 20 times.";
        let one = [
            user(),
            tool("Bash", "succeeded", "ls"),
            said(&format!("{lead}\n\nMore."), false),
        ];
        let placed = place(&one, false);
        assert!(placed[&3].lead_in_panel && !placed[&3].grouped);
        let panel = placed[&1].activity.as_ref().unwrap();
        assert_eq!(
            (panel.panel, panel.narration.as_deref()),
            (false, Some(shown))
        );
        // Nothing else in the answer: no row is left of it.
        let only = [user(), tool("Bash", "succeeded", "ls"), said(lead, false)];
        let placed = place(&only, false);
        assert!(placed[&3].lead_in_panel && placed[&3].grouped);
        // No calls, no panel: the answer keeps all of it.
        assert!(place(&[user(), said(lead, false)], false).is_empty());
        // The agent went on after it: it stays the answer.
        let more = [
            user(),
            tool("Bash", "succeeded", "ls"),
            said(&format!("{lead}\n\nMore."), false),
            tool("Bash", "succeeded", "pwd"),
            said("That's all.", false),
        ];
        let placed = place(&more, false);
        assert!(!placed[&3].details && placed[&3].lead_in_panel);
        let panel = placed[&1].activity.as_ref().unwrap();
        assert_eq!(panel.narration.as_deref(), Some(shown));
    }

    #[test]
    fn a_stopped_turn_says_what_it_was_doing() {
        let rows = [
            user(),
            said("Running the tests.", true),
            tool("Bash", "failed", "make test"),
            marker(Marker::Stopped(TurnOutcome::Interrupted)),
        ];
        let panel = place(&rows, false)[&1].activity.clone().unwrap();
        assert_eq!(panel.phase, TurnPhase::Stopped);
        assert_eq!(panel.narration.as_deref(), Some("Running the tests."));
    }

    #[test]
    fn the_facts_come_from_the_calls() {
        let edit = |path: &str, old: &str, new: &str, state: &str| {
            json!({"row": "tool", "call": "c", "name": "Edit", "state": state, "output": "",
                "input": {"file_path": path, "old_string": old, "new_string": new}})
        };
        let memory = |tool: &str| {
            json!({"row": "tool", "call": "c", "name": format!("mcp__aitvaras__aitvaras_memory_{tool}"),
                "state": "succeeded", "output": "{}", "input": {}})
        };
        let mut warned = tool("Bash", "succeeded", "scp a b:");
        warned["flagged"] = json!("It copies the database.");
        // Its red line says it all: not counted again.
        warned["warnings"] = json!(["sends_data"]);
        let mut looks_risky = tool("Bash", "succeeded", "rm -rf build");
        looks_risky["warnings"] = json!(["deletes_files"]);
        let mut goes_on = tool("Bash", "succeeded", "make check");
        goes_on["output"] = json!("Command running in background with ID: b1.");
        let mut denied = tool("Bash", "failed", "rm -rf /tmp/x");
        denied["state"] = json!({"denied": {"reason": "no"}});
        denied["flagged"] = json!("Never ran.");
        let rows = [
            user(),
            tool("Bash", "failed", "cargo test"),
            edit("a.rs", "one", "one\ntwo", "succeeded"),
            edit("a.rs", "x", "y", "succeeded"),
            edit("b.rs", "x", "y", "failed"),
            json!({"row": "tool", "call": "c", "name": "Write", "state": "succeeded",
                "output": "The file c.rs has been updated.", "input": {"file_path": "c.rs", "content": "a"}}),
            tool("Bash", "succeeded", "cargo test"),
            tool("BashOutput", "succeeded", ""),
            looks_risky,
            goes_on,
            warned,
            denied,
            memory("save"),
            memory("find"),
        ];
        let panel = place(&rows, false)[&1].activity.clone().unwrap();
        let file = |path: &str, added, removed| FileChange {
            path: path.into(),
            added,
            removed,
        };
        assert_eq!(
            panel.changes,
            [file("a.rs", Some(2), Some(1)), file("c.rs", None, None)]
        );
        assert_eq!(panel.files, 2);
        // The check's latest result, once.
        assert_eq!(
            panel.checks,
            [
                CheckResult {
                    command: "cargo test".into(),
                    passed: Some(true)
                },
                CheckResult {
                    command: "make check".into(),
                    passed: None
                }
            ]
        );
        assert_eq!((panel.commands, panel.memories), (5, 1));
        assert_eq!(
            panel.alerts,
            ["The reviewer would have stopped this: It copies the database."]
        );
        assert_eq!(panel.warned.as_deref(), Some("1 command deleted files"));
    }

    /// The summary counts the commands with a warning and never shows them;
    /// only one that failed stands out.
    #[test]
    fn commands_with_a_warning_are_counted_not_listed() {
        let run = |state: &str, warnings: Value| {
            let mut row = tool("Bash", state, "ssh build.example 'rm -r /srv/old'");
            row["warnings"] = warnings;
            row
        };
        let facts = |rows: &[Value]| {
            let rows: Vec<_> = std::iter::once(user())
                .chain(rows.iter().cloned())
                .collect();
            let panel = place(&rows, false)[&1].activity.clone().unwrap();
            (panel.warned, panel.alerts)
        };
        let remote = json!(["other_computer build.example"]);
        let both = json!(["deletes_files", "other_computer other.example"]);
        assert_eq!(
            facts(&[
                run("succeeded", remote.clone()),
                run("succeeded", both.clone()),
                run("succeeded", json!([])),
            ]),
            (
                Some("1 command deleted files, 2 ran on another computer".into()),
                vec![]
            )
        );
        let mut denied = run("failed", both.clone());
        denied["state"] = json!({"denied": {"reason": "no"}});
        assert_eq!(
            facts(&[run("succeeded", json!([])), run("failed", both), denied]),
            (
                None,
                vec![
                    "1 command with a warning failed: Deletes files, Runs on another computer"
                        .to_owned()
                ]
            )
        );
    }

    /// Claude's shell stays in the folder a command went to; Codex names
    /// each command's.
    #[test]
    fn a_check_that_passes_later_replaces_its_failure() {
        let shown = |rows: &[Value]| -> Vec<_> {
            let panel = place(rows, false)[&1].activity.clone().unwrap();
            let checks = panel.checks.into_iter();
            checks.map(|c| (c.command, c.passed)).collect()
        };
        let claude = [
            user(),
            tool("Bash", "succeeded", "cd web"),
            tool("Bash", "failed", "cargo test"),
            tool("Bash", "succeeded", "cargo test"),
        ];
        assert_eq!(shown(&claude), [("cargo test".into(), Some(true))]);
        // The shell didn't stay in `web`, so this is another one's result.
        let claude = [
            user(),
            tool("Bash", "failed", "cd web && cargo test"),
            tool("Bash", "succeeded", "cargo test"),
        ];
        assert_eq!(
            shown(&claude),
            [
                ("cargo test in web".into(), Some(false)),
                ("cargo test".into(), Some(true))
            ]
        );
        let mut nowhere = tool("Bash", "failed", "cd web && cargo test");
        nowhere["output"] = json!("Exit code 1\n(eval):cd:1: no such file or directory: web");
        let mut later = tool("Bash", "succeeded", "cd web && cargo test");
        later["output"] = json!("Command was moved to the background (ID: b1)");
        let first = || tool("Bash", "succeeded", "cd web && cargo test");
        let again = || tool("Bash", "succeeded", "cargo test");
        assert_eq!(
            shown(&[user(), first(), nowhere, again()]),
            [("cargo test".into(), Some(true))]
        );
        assert_eq!(
            shown(&[user(), later, again()]),
            [
                ("cargo test in web".into(), None),
                ("cargo test".into(), Some(true))
            ]
        );
        let mut out = tool("Bash", "succeeded", "cd ../lib && ls");
        out["output"] = json!("a\nShell cwd was reset to /repo");
        let mut lib = tool("Bash", "succeeded", "cd ../lib && cargo test");
        lib["output"] = json!("ok\nShell cwd was reset to /repo");
        assert_eq!(
            shown(&[user(), out, tool("Bash", "failed", "cargo test"), lib]),
            [
                ("cargo test".into(), Some(false)),
                ("cargo test in ../lib".into(), Some(true))
            ]
        );
        let codex = |state: &str, cwd: &str| {
            let mut call = tool("Bash", state, "cargo test");
            call["input"]["cwd"] = json!(cwd);
            call
        };
        let rows = [
            user(),
            codex("failed", "/a"),
            codex("succeeded", "/b"),
            codex("succeeded", "/b"),
        ];
        assert_eq!(
            shown(&rows),
            [
                ("cargo test in /a".into(), Some(false)),
                ("cargo test in /b".into(), Some(true))
            ]
        );
    }

    /// The answer never disappears into the closed details.
    #[test]
    fn an_answer_before_a_last_call_stays_in_the_chat() {
        let call = || tool("Bash", "succeeded", "ls");
        let long = "First.\n\nSecond.";
        let below = |placed: &BTreeMap<u64, Placement>| placed[&1].activity.clone().unwrap().below;

        let rows = [user(), call(), said(long, false), call()];
        assert_eq!(details(&place(&rows, true)), [2, 3, 4], "it may go on");
        let placed = place(&rows, false);
        assert_eq!((details(&placed), below(&placed)), (vec![2, 4], 4));

        // Its last words, not what it said on the way.
        let rows = [
            user(),
            said(long, false),
            call(),
            said("Finished: done.\n\nMore.", false),
            call(),
            said("Saved.", false),
        ];
        let placed = place(&rows, false);
        assert_eq!((details(&placed), below(&placed)), (vec![2, 3, 5], 6));
        let activity = placed[&1].activity.clone().unwrap();
        assert_eq!(activity.narration.as_deref(), Some("Done."));

        // Without that paragraph too, whatever stands beside the last call.
        for last in [
            [call(), said("Saved.", false)],
            [said("Saving this to memory.", false), call()],
        ] {
            let mut rows = vec![user(), call(), said(long, false)];
            rows.extend(last);
            assert!(!details(&place(&rows, false)).contains(&3));
        }
        // Long words on the way are none.
        let rows = [
            user(),
            said(long, false),
            call(),
            call(),
            call(),
            said("Done.", false),
        ];
        assert_eq!(details(&place(&rows, false)), [2, 3, 4, 5]);

        // What it was about to do is no answer.
        let rows = [user(), call(), said("Running the tests.", false), call()];
        assert_eq!(details(&place(&rows, false)), [2, 3, 4]);
    }

    /// Saving a memory after the answer doesn't end it, however short it is.
    #[test]
    fn an_answer_before_a_saved_memory_is_the_answer() {
        let save = || tool("mcp__aitvaras__aitvaras_memory_save", "succeeded", "x");
        let find = || tool("mcp__aitvaras__aitvaras_memory_find", "succeeded", "x");
        let rows = |last| {
            [
                user(),
                tool("Bash", "succeeded", "ls"),
                said("Done.", false),
                last,
            ]
        };
        for active in [true, false] {
            // It waits in the panel until the turn is over, as a last sentence does.
            let expected: &[u64] = if active { &[2, 3, 4] } else { &[2, 4] };
            let placed = place(&rows(save()), active);
            assert_eq!(details(&placed), expected);
        }
        assert_eq!(details(&place(&rows(find()), false)), [2, 3, 4]);
        let placed = place(
            &[user(), said("I'll keep that in mind.", false), save()],
            false,
        );
        assert_eq!(details(&placed), [3]);
        let panel = placed[&1].activity.as_ref().unwrap();
        assert_eq!((panel.below, panel.narration.as_deref()), (3, None));
        // Its words for the box, too.
        let rows = [
            user(),
            save(),
            said("It waits.\n\nIn short: fixed.", false),
            save(),
            save(),
            save(),
        ];
        let placed = place(&rows, false);
        assert!(placed[&3].lead_in_panel && !placed[&3].details);
    }

    /// Green is only for a turn that left nothing to do.
    #[test]
    fn a_box_says_whether_something_is_open() {
        let open = |rows: &[Value]| place(rows, false)[&1].activity.as_ref().unwrap().open;
        let ends = |text: &str| said(&format!("It waits.\n\n{text}"), false);
        let check = |state| tool("Bash", state, "cargo test");
        assert!(!open(&[
            user(),
            check("succeeded"),
            ends("In short: done.")
        ]));
        assert!(open(&[
            user(),
            check("succeeded"),
            ends("Still open: the docs.")
        ]));
        assert!(open(&[user(), check("failed"), ends("In short: done.")]));
        let mut flagged = tool("Bash", "succeeded", "scp a b:");
        flagged["flagged"] = json!("It copies the database.");
        assert!(open(&[user(), flagged, ends("In short: done.")]));
        let plan = |status| {
            json!({"row": "tool", "call": "p", "name": PLAN_TOOL, "state": "succeeded", "output": "",
                "input": {"steps": [{"text": "Fix `it`", "status": status}]}})
        };
        assert!(!open(&[
            user(),
            check("succeeded"),
            plan("completed"),
            ends("In short: a.")
        ]));
        let rows = [
            user(),
            check("succeeded"),
            plan("pending"),
            ends("In short: a."),
        ];
        assert!(open(&rows));
        let panel = place(&rows, false)[&1].activity.clone().unwrap();
        assert_eq!(panel.steps[0].text, "Fix it");
        // A stopped turn says so itself.
        let mut rows = rows.to_vec();
        rows.push(marker(Marker::Stopped(TurnOutcome::Interrupted)));
        assert!(!open(&rows));

        // A proposal under the last box waits; an earlier box is as it was.
        let turn = [
            user(),
            tool("Bash", "succeeded", "ls"),
            ends("In short: done."),
        ];
        let rows = stored(&[turn.clone(), turn].concat());
        let mut turns = Turns::default();
        load(&mut turns, &rows, (1, 6), 1);
        let asked = Now {
            asks: true,
            ..now(false, 6)
        };
        let placed = turns.place(Some((1, 6)), &asked);
        let open = |seq| placed[&seq].activity.as_ref().unwrap().open;
        assert_eq!((open(1), open(4)), (false, true));
    }

    /// Two replies with words for the box: what is open wins, and the other
    /// stays in the chat.
    #[test]
    fn a_later_reply_doesnt_hide_what_is_open() {
        let save = || tool("mcp__aitvaras__aitvaras_memory_save", "succeeded", "x");
        let rows = |first: &str, second: &str| {
            [
                user(),
                tool("Bash", "succeeded", "ls"),
                said(first, false),
                save(),
                said(second, false),
            ]
        };
        let asks = "Still open: I need your password.";
        let saved = "In short: saved a note too.";
        for (first, second, boxed, other) in [
            (asks, saved, 3, 5),
            (saved, asks, 5, 3),
            ("Finished: one.", "Finished: two.", 5, 3),
        ] {
            let placed = place(&rows(first, second), false);
            let panel = placed[&1].activity.as_ref().unwrap();
            assert_eq!(panel.open, first == asks || second == asks);
            assert_eq!(panel.narration.as_deref() == Some(asks), panel.open);
            assert!(placed[&boxed].lead_in_panel && placed[&boxed].grouped);
            // Its row is an ordinary one.
            assert!(!placed.contains_key(&other), "{first} {second}");
        }
        let long = format!("It is long.\n\n{asks}");
        let placed = place(&rows(&long, saved), false);
        assert!(placed[&1].activity.as_ref().unwrap().open);
        // Work or an answered card in between may have settled it.
        for settles in [tool("Bash", "succeeded", "ls"), card(true)] {
            for first in [asks, &long] {
                let mut settled = rows(first, saved);
                settled[3] = settles.clone();
                let placed = place(&settled, false);
                let panel = placed[&1].activity.as_ref().unwrap();
                assert!(!panel.open, "{first}");
                assert_eq!(panel.narration.as_deref(), Some("Saved a note too."));
            }
        }
        // A card before it settles nothing, and one nobody answered neither.
        for (at, answered) in [(2, true), (4, false)] {
            let mut waits = rows(asks, saved).to_vec();
            waits.insert(at, card(answered));
            assert!(place(&waits, false)[&1].activity.as_ref().unwrap().open);
        }
        // The user's yes to saving the memory settles nothing else.
        let mut saves = rows(asks, saved).to_vec();
        saves.insert(
            3,
            json!({"row": "card", "request": "r", "answered": true,
            "kind": {"approval": {"tool": "mcp__aitvaras__aitvaras_memory_save", "input": {}}}}),
        );
        assert!(place(&saves, false)[&1].activity.as_ref().unwrap().open);
        // While it runs, the one that isn't in the box is a row of the chat.
        let placed = place(&rows(asks, "In short: these:\n\n- a\n- b"), true);
        assert!(placed[&3].grouped && !placed.contains_key(&5));
    }

    #[test]
    fn the_last_answer_suggests_the_next_message() {
        let all = |rows: &[Value]| {
            let mut turns = Turns::default();
            let end = rows.len() as u64;
            load(&mut turns, &stored(rows), (1, end), 1);
            turns.suggestions(end)
        };
        let answer = |text: &str| {
            let mut row = said(text, false);
            row["suggestions"] = json!(["Run it on the phone too"]);
            row
        };
        let shows = ["Run it on the phone too"];
        assert_eq!(all(&[user(), answer("Done.")]), shows);
        let save = tool("mcp__aitvaras__aitvaras_memory_save", "succeeded", "x");
        assert_eq!(all(&[user(), answer("Done."), save]), shows);
        let stopped = marker(Marker::Stopped(TurnOutcome::Interrupted));
        for rows in [
            [user(), answer("Shall I push it?")],
            [user(), answer("Shall I push it?\n\nIn short: it works.")],
            [
                user(),
                answer("It works.\n\n**Still open:** may I push it?**"),
            ],
            // Answered already, or a later answer without any.
            [answer("Done."), user()],
            [answer("Done."), said("Saved a note.", false)],
            [answer("Done."), stopped],
        ] {
            assert!(all(&rows).is_empty(), "{rows:?}");
        }
    }

    /// A progress note isn't written as Markdown unless it has its marks.
    #[test]
    fn a_progress_note_keeps_its_names() {
        let rows = stored(&[
            user(),
            tool("Bash", "succeeded", "ls"),
            said("Reading __init__.py now.", true),
            tool("Bash", "succeeded", "ls"),
        ]);
        let mut turns = Turns::default();
        load(&mut turns, &rows, (1, 4), 1);
        for (streaming, shows) in [
            ("", "Reading __init__.py now."),
            ("Editing __init__.py now.", "Editing __init__.py now."),
            ("Editing `__init__.py` **now**.", "Editing __init__.py now."),
            ("In short: it is __done__.", "It is done."),
        ] {
            let now = Now {
                streaming,
                ..now(true, 4)
            };
            let placed = turns.place(Some((1, 4)), &now);
            let panel = placed[&1].activity.as_ref().unwrap();
            assert_eq!(panel.narration.as_deref(), Some(shows));
        }
        // Words for the box look the same once they are stored.
        let rows = [
            user(),
            tool("Bash", "succeeded", "ls"),
            said("In short: it is __done__.", false),
        ];
        for active in [true, false] {
            let panel = place(&rows, active)[&1].activity.clone().unwrap();
            assert_eq!(panel.narration.as_deref(), Some("It is done."));
        }
    }

    /// Notes that come after a turn don't push its box down.
    #[test]
    fn what_the_chat_notes_afterwards_stays_below_the_box() {
        let rows = [
            user(),
            tool("Bash", "succeeded", "ls"),
            said("One.\n\nTwo.", false),
            marker(Marker::Reconnected),
            marker(Marker::Overlap("Another chat edits a.rs too.".into())),
        ];
        let panel = place(&rows, false)[&1].activity.clone().unwrap();
        assert_eq!((panel.below, panel.phase), (3, TurnPhase::Stopped));
    }

    /// A file the box names opens, as in the answer.
    #[test]
    fn a_boxes_words_find_their_files() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a.md"), "x").unwrap();
        let rows = stored(&[
            user(),
            tool("Bash", "succeeded", "ls"),
            said(
                "Done.\n\nIn short: see [the notes](a.md) and `b.md`.",
                false,
            ),
        ]);
        let places = Places::new(Some(folder.path().to_owned()));
        let mut turns = Turns::default();
        load(&mut turns, &rows, (1, 3), 1);
        let state = Now {
            places: Some(&places),
            ..now(false, 3)
        };
        let placed = turns.place(Some((1, 3)), &state);
        let blocks = &placed[&1].activity.as_ref().unwrap().said;
        let crate::markdown::MdBlockKind::Paragraph { spans } = &blocks[0].kind else {
            panic!("{blocks:?}");
        };
        let files: Vec<_> = spans.iter().filter(|span| span.file.is_some()).collect();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].text, "the notes");
    }

    /// A turn Aitvaras opens is one of its own: the answer before it stays.
    #[test]
    fn instructions_from_aitvaras_open_a_turn() {
        let rows = [
            user(),
            said("One.\n\nTwo.", false),
            marker(Marker::Notice("Commit your work.".into())),
            tool("Bash", "succeeded", "git commit -am x"),
            said("Committed.", false),
        ];
        for active in [true, false] {
            let placed = place(&rows, active);
            assert!(!details(&placed).contains(&2));
            assert_eq!(placed[&3].activity.as_ref().unwrap().first, 3);
        }
    }

    #[test]
    fn a_sentence_is_measured_in_characters() {
        assert!(is_sentence(&"я".repeat(MAX_SENTENCE)));
        assert!(!is_sentence(&"я".repeat(MAX_SENTENCE + 1)));
    }

    /// While the Auto reviewer judges a call, nothing needs the user: no
    /// card comes and goes below the panel.
    #[test]
    fn a_request_under_review_stays_in_the_details() {
        let rows = stored(&[user(), tool("Bash", "running", "ls"), card(false)]);
        let mut turns = Turns::default();
        load(&mut turns, &rows, (1, 3), 1);
        let below = |placed: &BTreeMap<u64, Placement>| {
            placed
                .values()
                .find_map(|place| Some(place.activity.as_ref()?.below))
        };
        let reviewed = turns.place(
            Some((1, 3)),
            &Now {
                reviewing: &[3],
                turned_down: &NONE,
                ..now(true, 3)
            },
        );
        assert_eq!(
            (details(&reviewed), below(&reviewed)),
            (vec![2, 3], Some(3))
        );
        // The reviewer stopped it: now it is the user's.
        let asked = turns.place(Some((1, 3)), &now(true, 3));
        assert_eq!((details(&asked), below(&asked)), (vec![2], Some(2)));
    }

    #[test]
    fn a_window_that_ends_inside_a_turn_still_knows_where_its_panel_is() {
        let mut rows = vec![user()];
        rows.extend((0..20).map(|n| tool("Bash", "succeeded", &format!("ls {n}"))));
        let rows = stored(&rows);
        let mut turns = Turns::default();
        load(&mut turns, &rows, (3, 6), 1);
        let placed = turns.place(Some((3, 6)), &now(false, 21));
        let (seq, panel) = placed
            .iter()
            .find_map(|(seq, place)| Some((*seq, place.activity.clone()?)))
            .unwrap();
        assert!((3..=6).contains(&seq));
        assert_eq!((panel.first, panel.below), (1, 21));
        assert_eq!(details(&placed), [3, 4, 5, 6]);
    }
}

#[cfg(test)]
mod outage_tests {
    use super::*;
    use aitvaras_agents::AgentKind;

    /// The words of `design/turns.json`, which both apps show.
    #[test]
    fn an_outage_reads_as_in_the_shared_cases() {
        let cases = include_str!("../../../../design/turns.json");
        let stuck = aitvaras_chat::Stuck {
            kind: aitvaras_chat::StuckKind::Offline,
            since_ms: 1,
        };
        let shown = TurnStuck::new(&stuck, AgentKind::Claude);
        assert_eq!(shown.kind, StuckKind::Network);
        assert!(cases.contains(&shown.note.unwrap_or_default()));
        let (text, tone) = crate::transcript::describe(&Marker::Reconnected);
        assert_eq!(text, "Connection was lost, continued automatically");
        assert_eq!(tone, crate::transcript::MarkerTone::Info);
        assert!(matches!(
            brief(Row::Marker(Marker::Reconnected)),
            Brief::Reconnected
        ));
    }
}

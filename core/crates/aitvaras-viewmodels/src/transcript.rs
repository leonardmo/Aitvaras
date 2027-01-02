//! One chat's transcript as a windowed list (chat.md, "Long chats stay
//! fast").
//!
//! Works like the activity log ([`crate::activity`]): the app subscribes to
//! the newest rows (`Tail`, while it follows the end) or to the rows around
//! one (`Around`, after the user scrolled away). Two things are new:
//!
//! - **Rows change in place.** A tool row gets its output and result, a
//!   card is answered. Those arrive as `Update` with the new rows; the
//!   app replaces the rows with the same `seq` and keeps its scroll
//!   position (the scroll rule is the app's).
//! - **Live state.** The chat's state and the text streaming in before its
//!   message completes are not rows; they arrive as `Live`. Streaming text
//!   belongs after the last row and is only sent while it isn't stored yet,
//!   so the app never shows it twice.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use aitvaras_agents::transcript::{CardDecision, Decided, Marker, Row, ToolState};
use aitvaras_agents::{FailureKind, Question, RequestKind, TurnOutcome, WakeReason};
use aitvaras_chat::{ChatService, Live, parse_agent, plain};
use aitvaras_contain::caught_now;
use aitvaras_model::{ChatId, handed};
use aitvaras_store::chats::{self, ChatStatus, StoredRow};
use aitvaras_store::meters::{self, Meter};
use aitvaras_store::mirrors;
use aitvaras_store::{Change, Store, StoreError, approvals};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::activity::WindowRequest;
use crate::approvals::labels;
use crate::chats::ChatState;
use crate::markdown::{ImageSource, Markdown, MdBlock, MdBlockKind, Places, may_turn_up};
use crate::memory::{self, MemoryLineView};
use crate::metrics::Metrics;
use crate::proposals::ProposalLineView;
use crate::streaming::StreamParser;
use crate::subscription::Screen;
use crate::turn_activity::{Now, Placement, StuckKind, TurnActivity, TurnStuck, Turns, split_lead};
use crate::turn_flow::{self, QueuedMessage, StopActions};
use crate::window::{self, Range, WindowPlan};

/// Tool output kept per row, from the end (the newest output matters most
/// while a command runs). The full output stays with the agent.
pub const MAX_TOOL_OUTPUT: usize = aitvaras_store::find::MAX_TOOL_OUTPUT;

/// Longest approval detail (the tool's input).
const MAX_DETAIL: usize = 4 * 1024;

/// Longest first line of a task on its row.
const MAX_LINE: usize = 200;

/// The same while the card waits: the user decides about all of it, also
/// about a call too long for the Auto reviewer (D33).
const MAX_WAITING_DETAIL: usize = 256 * 1024;

/// The Auto reviewer at work on an approval request (D33): the row says
/// "Reviewing…" with the stage and the time since `started_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ReviewingView {
    pub stage: ReviewStage,
    /// When the review began, in Unix milliseconds.
    pub started_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ReviewStage {
    /// The short yes-or-no.
    Quick,
    /// The reasoned look at what the first stage flagged.
    Reasoned,
}

impl From<&aitvaras_chat::Reviewing> for ReviewingView {
    fn from(reviewing: &aitvaras_chat::Reviewing) -> Self {
        ReviewingView {
            stage: match reviewing.stage {
                aitvaras_chat::reviewer::Stage::Quick => ReviewStage::Quick,
                aitvaras_chat::reviewer::Stage::Reasoned => ReviewStage::Reasoned,
            },
            started_ms: reviewing.started_ms,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ToolRowState {
    Running,
    WaitingForApproval,
    Succeeded,
    Failed,
    Denied,
    /// Stopped before it ran: the turn ended first (S2).
    NotRun,
}

impl ToolRowState {
    /// The row's state. A call the policy cancelled because the turn
    /// stopped reports a failure with the cancel text; it never ran, so it
    /// shows as not run, once, without that text.
    pub fn of(state: &ToolState, output: &str) -> Self {
        match state {
            ToolState::Running => Self::Running,
            ToolState::WaitingForApproval => Self::WaitingForApproval,
            ToolState::Succeeded => Self::Succeeded,
            ToolState::Failed if Self::cancelled(output) => Self::NotRun,
            ToolState::Failed => Self::Failed,
            ToolState::Denied { .. } => Self::Denied,
        }
    }

    pub(crate) fn cancelled(output: &str) -> bool {
        output.trim() == aitvaras_policy::CallResult::Cancelled.message_for_agent()
    }
}

/// What an attachment is, for its icon and preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum AttachmentKind {
    Image,
    Pdf,
    File,
}

/// An attachment, staged in the composer or sent with a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct AttachmentView {
    pub id: String,
    pub name: String,
    pub kind: AttachmentKind,
    pub media_type: String,
    pub bytes: u64,
    /// An image's size in pixels, upright.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// The file on this device, for a thumbnail and Quick Look. `None` for
    /// a mirrored chat's attachment, which stays on its own device.
    pub path: Option<String>,
    /// The size the agent got, when an image was scaled down.
    pub sent_width: Option<u32>,
    pub sent_height: Option<u32>,
}

impl AttachmentView {
    pub(crate) fn new(attachment: &aitvaras_agents::AttachmentRef, path: Option<PathBuf>) -> Self {
        let kind = if attachment.media_type.starts_with("image/") {
            AttachmentKind::Image
        } else if attachment.media_type == "application/pdf" {
            AttachmentKind::Pdf
        } else {
            AttachmentKind::File
        };
        let scaled = attachment.sent.as_ref().filter(|sent| {
            Some(sent.width) != attachment.width || Some(sent.height) != attachment.height
        });
        AttachmentView {
            id: attachment.id.to_string(),
            name: attachment.name.clone(),
            kind,
            media_type: attachment.media_type.clone(),
            bytes: attachment.bytes,
            width: attachment.width,
            height: attachment.height,
            path: path.map(|path| path.to_string_lossy().into_owned()),
            sent_width: scaled.map(|sent| sent.width),
            sent_height: scaled.map(|sent| sent.height),
        }
    }
}

/// How a marker looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum MarkerTone {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct QuestionOptionView {
    pub label: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct QuestionView {
    /// The key its answer goes under.
    pub id: String,
    pub prompt: String,
    pub options: Vec<QuestionOptionView>,
    pub multiple: bool,
    /// Whether a typed answer is allowed besides the options.
    pub free_text: bool,
}

impl From<&Question> for QuestionView {
    fn from(question: &Question) -> Self {
        QuestionView {
            id: question.id.clone(),
            prompt: question.prompt.clone(),
            options: question
                .options
                .iter()
                .map(|option| QuestionOptionView {
                    label: option.label.clone(),
                    description: option.description.clone(),
                })
                .collect(),
            multiple: question.multiple,
            free_text: question.free_text,
        }
    }
}

/// What became of a card, for its resolved line: "Allowed on Phone".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct SettledView {
    pub words: String,
    pub mark: SettledMark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum SettledMark {
    Yes,
    No,
    Gone,
}

/// What one transcript row shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TranscriptItem {
    /// The user's message. `accepted` turns true once the agent took it.
    User {
        text: String,
        accepted: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<AttachmentView>,
        /// Sent into a running turn, and read there ("Delivered").
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[cfg_attr(feature = "ffi", uniffi(default))]
        into_turn: bool,
    },
    /// A message the user didn't type (`aitvaras_model::handed`): never
    /// shown as theirs.
    Handed {
        /// "Task from", before the name of the chat, or a sentence alone.
        summary: String,
        /// The chat it is from, by name and, where it can be opened, by ID.
        from: Option<String>,
        chat: Option<String>,
        /// The first line of `text`.
        line: String,
        /// What the other chat's agent wrote; empty for a note of Aitvaras.
        text: String,
        /// What Aitvaras itself told the agent.
        instructions: String,
        /// The user changed the text before the start.
        edited: bool,
    },
    /// The agent's answer, or a progress note between tool calls
    /// (`commentary`, shown quieter), as Markdown blocks.
    Assistant { answer: Markdown, commentary: bool },
    Tool {
        name: String,
        /// The command, path or input in one line.
        summary: String,
        state: ToolRowState,
        /// Why it was denied, as the agent was told.
        reason: Option<String>,
        /// The end of the output, at most [`MAX_TOOL_OUTPUT`] bytes.
        output: String,
        /// Whether earlier output was cut off.
        output_cut: bool,
        /// What a command deserves a second look for (D30), such as
        /// "Deletes files".
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<String>,
        /// Why the Auto reviewer would have stopped it, for a call that ran
        /// in Full access (D33).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ffi", uniffi(default))]
        flagged: Option<String>,
        /// A finished memory tool call (D20): the app shows this line, with
        /// Undo, instead of the tool row.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ffi", uniffi(default))]
        memory: Option<MemoryLineView>,
        /// The files a Read or an edit names, exactly as the call has
        /// them, for the app's previewer; `summary` is cut and collapsed.
        /// Empty where the chat's files aren't on this device: in a copy
        /// of another device's chat and on a screen served elsewhere.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "ffi", uniffi(default = []))]
        files: Vec<String>,
        /// The call in plain words, such as "Searched the web", where the
        /// tool's name isn't one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ffi", uniffi(default))]
        label: Option<String>,
        /// The configuration proposal this call made, with the user's
        /// answer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ffi", uniffi(default))]
        proposal: Option<ProposalLineView>,
    },
    Conversation {
        id: String,
        summary: String,
        detail: String,
        cancellable: bool,
        /// The chat it is from, or went to, for Open (#595).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ffi", uniffi(default))]
        subchat: Option<String>,
    },
    /// A local command and its output.
    Command { command: String, output: String },
    /// The agent asks to run a tool. Answer with `Core::approve` / `deny`
    /// using `card_id`.
    Approval {
        request: String,
        /// The policy's card while it waits; missing for a moment while it's
        /// created, and once the request is answered.
        card_id: Option<String>,
        tool: String,
        summary: String,
        detail: String,
        /// As on a tool row (D30). Information only.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<String>,
        /// Whether "Always allow in this project" can be offered.
        can_allow_for_project: bool,
        /// The one command it would store instead, exactly as it is stored.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ffi", uniffi(default))]
        always_command: Option<String>,
        answered: bool,
        /// Whether its buttons work now.
        actionable: bool,
        /// While the Auto reviewer judges the call (D33): no buttons yet.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reviewing: Option<ReviewingView>,
        /// Why the Auto reviewer stopped the call, on its card (D33).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocked: Option<String>,
        /// Why it couldn't judge the call at all, such as one too long for
        /// it: a calm note, not a warning.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ffi", uniffi(default))]
        unreviewed: Option<String>,
        /// As on a tool row: "Search the web".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ffi", uniffi(default))]
        label: Option<String>,
        /// What became of it, once the card no longer waits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ffi", uniffi(default))]
        settled: Option<SettledView>,
    },
    /// A plan to approve before the agent implements it.
    Plan {
        request: String,
        plan: Markdown,
        answered: bool,
        actionable: bool,
        /// As on an approval.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ffi", uniffi(default))]
        settled: Option<SettledView>,
    },
    Questions {
        request: String,
        questions: Vec<QuestionView>,
        answered: bool,
        actionable: bool,
        /// As on an approval.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ffi", uniffi(default))]
        settled: Option<SettledView>,
    },
    /// A compact line: stopped, compacted, a setup problem.
    Marker { text: String, tone: MarkerTone },
    /// The catch-up handover that went to a new agent (#282): "Caught up
    /// on N messages", the exact text sent (shown on Show) and the
    /// transcript file it names.
    CaughtUp {
        text: String,
        handover: String,
        file: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct TranscriptRow {
    /// Position in the chat, from 1. Stable: use it as the row's identity.
    pub seq: u64,
    pub item: TranscriptItem,
    /// Shown in its turn's activity panel: the app draws no row for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub grouped: bool,
    /// The turn's activity panel, drawn below this row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub activity: Option<TurnActivity>,
    /// Belongs to its turn's list of details, which a screen with the panel
    /// below the work (`TurnActivity::below`) shows only when asked. Unlike
    /// `grouped`, also set where the row must be found some other way:
    /// calls with a warning, memory lines, answered cards, longer messages.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub details: bool,
}

impl TranscriptRow {
    fn placed(&mut self, placement: Option<&Placement>) {
        self.details = placement.is_some_and(|place| place.details);
        self.grouped = placement.is_some_and(|place| place.grouped);
        self.activity = placement.and_then(|place| place.activity.clone());
    }
}

/// The context reported by the running CLI and the exact size of text
/// Aitvaras added. Both counts travel with the transcript's live state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ContextGauge {
    pub used_tokens: Option<u64>,
    pub window_tokens: Option<u64>,
    pub added_bytes: u64,
    pub can_compact: bool,
    pub compact_queued: bool,
    /// How fast a local model answered last; `None` on the other agents,
    /// which have limits instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub tokens_per_second: Option<u32>,
}

impl ContextGauge {
    fn new(meter: Meter, live: &Live) -> Self {
        Self {
            used_tokens: meter.used,
            window_tokens: meter.window,
            added_bytes: live.added_context_bytes,
            can_compact: (meter.used.zip(meter.window))
                .is_some_and(|(used, window)| u128::from(used) * 10 >= u128::from(window) * 7),
            compact_queued: live.compact_queued,
            tokens_per_second: meter.speed,
        }
    }
}

/// The chat besides its rows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct TranscriptLive {
    pub state: ChatState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub context: Option<ContextGauge>,
    /// Messages waiting for their turn, pinned above the composer. An
    /// older peer sends none.
    #[serde(default)]
    pub queue: Vec<QueuedMessage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default = []))]
    /// Subchats to start, a card each, oldest first (#595).
    pub workers: Vec<crate::WorkerCard>,
    /// Configuration proposals that still need the user, oldest first, and
    /// hosted servers that connected since their last message.
    /// They wait independently of the running turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default = []))]
    pub proposals: Vec<crate::proposals::ProposalView>,
    /// The queue waits for the user (a turn stopped or failed), also while a
    /// turn runs that the agent started, or Continue after the user's Stop:
    /// their next message or "Send now" resumes it.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub queue_paused: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub automation_paused: bool,
    /// What the stopped row offers, while there is one.
    pub stop: Option<StopActions>,
    /// When the agent's next wake-up is due (Unix ms).
    pub next_wakeup_ms: Option<u64>,
    /// Calls through Aitvaras's tools the Auto reviewer judges now (D33),
    /// oldest first. Their rows come from the CLI and stay as they are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub reviewing: Vec<ToolReviewView>,
    /// Servers its agent started that run now (D31), oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub servers: Vec<ServerView>,
    /// A switch to another agent waits for the next message (#282): what
    /// it will catch up on, and the over-budget card while a message
    /// waits for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub handover: Option<HandoverView>,
    /// The chat's other agents that kept a session here, for the Model
    /// menu's dot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub sessions: Vec<BackendSessionView>,
    /// Since when a running turn gives no sign of life (Unix ms), for older
    /// apps; the panel has it in [`TurnActivity::stuck`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub quiet_since_ms: Option<u64>,
    /// Up to three messages the user could send next, below the last answer.
    /// The app hides them while there is something in the message box.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default = []))]
    pub suggestions: Vec<String>,
    /// The review of what the chat changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub review: Option<crate::ReviewView>,
    /// A review can be started, or why not. The button stands in the last
    /// answer's box, and in the chat's menu.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub review_offer: Option<crate::ReviewOffer>,
}

/// A pending switch's catch-up (#282).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct HandoverView {
    pub from: crate::ChatAgent,
    pub to: crate::ChatAgent,
    /// Messages the new agent hasn't seen.
    pub messages: u64,
    /// Estimated tokens of the whole handover (UTF-8 bytes ÷ 4).
    pub tokens: u64,
    /// What the new model takes at once, in tokens.
    pub budget: u64,
    pub over_budget: bool,
    /// "Send everything" fits the new model's known window.
    pub everything: bool,
    /// While a message waits for the user's choice.
    pub card: Option<HandoverCardView>,
    /// The accounts' ids, as in [`BackendSessionView::account`].
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = ""))]
    pub from_account: String,
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = ""))]
    pub to_account: String,
}

/// The over-budget card (#282).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct HandoverCardView {
    /// The queued message that waits for the answer.
    pub queued: Option<String>,
    /// Why "Summarize" is greyed, when it is.
    pub summarize_blocked: Option<String>,
    /// The old agent writes the summary now.
    pub summarizing: bool,
    /// Why the last summary didn't arrive.
    pub failed: Option<String>,
}

/// Another agent with a session in the chat (#282).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct BackendSessionView {
    pub agent: crate::ChatAgent,
    /// Messages since it last ran.
    pub new_messages: u64,
    /// The account's id, also the first one's. Empty from an older peer.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = ""))]
    pub account: String,
}

impl HandoverView {
    fn from(state: aitvaras_chat::HandoverState) -> Self {
        Self {
            from: crate::ChatAgent::of(state.from.kind),
            to: crate::ChatAgent::of(state.to.kind),
            from_account: state.from.name(),
            to_account: state.to.name(),
            messages: state.messages,
            tokens: state.tokens,
            budget: state.budget,
            over_budget: state.over_budget,
            everything: state.everything,
            card: state.card.map(|card| HandoverCardView {
                queued: card.queued.map(|id| id.to_string()),
                summarize_blocked: card.summarize_blocked,
                summarizing: card.summarizing,
                failed: card.failed,
            }),
        }
    }
}

/// A server the chat's agent started (`run_with_ports`, D31).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ServerView {
    /// For [`crate::TurnAction::StopServer`].
    pub id: u64,
    /// "Server on port 3000".
    pub title: String,
    pub command: String,
    pub started_ms: u64,
}

impl From<&aitvaras_tools::ports::RunningServer> for ServerView {
    fn from(server: &aitvaras_tools::ports::RunningServer) -> Self {
        let ports: Vec<String> = server.ports.iter().map(u16::to_string).collect();
        let word = if ports.len() == 1 { "port" } else { "ports" };
        Self {
            id: server.id,
            title: format!("Server on {word} {}", ports.join(", ")),
            command: (server.command.split_whitespace())
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(200)
                .collect(),
            started_ms: server.started_ms,
        }
    }
}

/// One call through Aitvaras's tools in the Auto reviewer's hands (D33).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ToolReviewView {
    /// The tool's title, such as "Save a memory".
    pub title: String,
    pub reviewing: ReviewingView,
}

impl ToolReviewView {
    fn from_live(live: &Live) -> Vec<Self> {
        live.reviewing_tools
            .iter()
            .map(|review| Self {
                title: review.title.clone(),
                reviewing: ReviewingView::from(&review.reviewing),
            })
            .collect()
    }
}

/// Text streaming in after the last row, before its message is stored
/// (chat.md, "Streaming answers"). Parsed like an answer, in two parts so
/// that an update carries only what changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct Streaming {
    /// Finished blocks. They never change; later updates only add to them.
    pub committed: Vec<MdBlock>,
    /// The blocks after them, still being written, with open formatting
    /// shown as if closed. Replaced on every change.
    pub tail: Vec<MdBlock>,
}

/// How the streaming text changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum StreamChange {
    /// Text started streaming, or replaced what streamed before.
    Start { streaming: Streaming },
    /// Blocks that finished (append them to `committed`), and the new tail.
    Grow {
        committed: Vec<MdBlock>,
        tail: Vec<MdBlock>,
    },
    /// The text was stored as a row, or the turn ended without it.
    End,
}

/// Applied in order. After each batch the app's rows equal the window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TranscriptPatch {
    /// Replace everything.
    Reset {
        rows: Vec<TranscriptRow>,
        /// Rows in the whole chat.
        total: u64,
        /// Rows after the window's last row.
        newer: u64,
        live: TranscriptLive,
        streaming: Option<Streaming>,
    },
    /// Rows added after the last row.
    Append {
        rows: Vec<TranscriptRow>,
    },
    /// Rows added before the first row.
    Prepend {
        rows: Vec<TranscriptRow>,
    },
    /// Drop this many rows from the start.
    TrimFront {
        count: u32,
    },
    /// Drop this many rows from the end.
    TrimBack {
        count: u32,
    },
    /// Rows that changed in place: replace the rows with the same `seq`.
    Update {
        rows: Vec<TranscriptRow>,
    },
    /// The chat's size changed without the window's rows changing.
    Counts {
        total: u64,
        newer: u64,
    },
    Live {
        live: TranscriptLive,
    },
    Stream {
        change: StreamChange,
    },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait TranscriptListener: Send + Sync {
    fn on_patches(&self, patches: Vec<TranscriptPatch>);
}

/// What the app holds.
#[derive(Debug)]
pub(crate) struct TranscriptState {
    range: Option<Range>,
    total: u64,
    /// The chat's revision the rows were read at.
    rev: u64,
    live: TranscriptLive,
    /// Rows in the window whose view depends on more than the row
    /// ([`depends_on_context`]): unanswered cards, whose buttons depend on
    /// the agent and the policy, answers with a missing picture, and
    /// memory lines, which show the memory as it is now.
    cards: BTreeMap<u64, Card>,
    /// How the app has the window's rows grouped into panels.
    placed: BTreeMap<u64, Placement>,
    stream: Option<StreamShown>,
}

/// What the app holds of the streaming text: the screen's parser holds the
/// committed blocks themselves.
#[derive(Debug)]
struct StreamShown {
    generation: u64,
    committed: usize,
    tail: Vec<MdBlock>,
}

impl TranscriptState {
    fn newer(&self) -> u64 {
        self.range.map_or(0, |(_, last)| self.total - last)
    }
}

pub(crate) struct TranscriptScreen {
    pub(crate) chat: ChatId,
    /// Read the mirror of another device's chat, not a chat of this
    /// device's own.
    pub(crate) mirror: bool,
    /// Shown on this device, so attachments carry their path here; not for
    /// a screen served to another device, where the path means nothing.
    pub(crate) local: bool,
    /// The user can run suggested commands from this screen (D39).
    pub(crate) runs: bool,
    /// The app is on another device and can ask for the pictures.
    pub(crate) pictures: bool,
    pub(crate) service: Arc<ChatService>,
    pub(crate) listener: Arc<dyn TranscriptListener>,
    pub(crate) metrics: Arc<Metrics>,
    /// The streaming text, parsed up to its last checkpoint.
    pub(crate) stream: StreamParser,
    /// The row count the streaming text follows: when it changes, the text
    /// is a new segment, even if it starts like the last one.
    pub(crate) stream_after: u64,
    /// The window's turns, for their activity panels.
    pub(crate) turns: Turns,
    /// The switch's state as last read, and what it was read for: the
    /// chat's revision, agents and status. It reads the whole transcript.
    pub(crate) switch: Option<(SwitchKey, Option<HandoverView>, Vec<BackendSessionView>)>,
    pub(crate) review: crate::reviews::Kept,
}

/// What the switch's state depends on.
pub(crate) type SwitchKey = (u64, String, String, ChatStatus);

/// A row whose view can change independently, and the view as the app has it.
type Card = (Row, TranscriptItem);

/// What a row's view depends on besides the row.
struct Context<'a> {
    mirror: bool,
    /// The chat's files are on this device.
    files_here: bool,
    /// The user can run the commands the agent suggests.
    runs: bool,
    conn: &'a Connection,
    /// The chat's ID, as memory changes name it.
    chat: String,
    live: &'a Live,
    placed: &'a BTreeMap<u64, Placement>,
    /// Where pictures and files in answers are looked for.
    places: Places,
    /// What the agent did, for the folders it worked in.
    turns: Option<&'a Turns>,
    /// Where this device keeps the chat's attachments; `None` for a
    /// mirror.
    attachments: Option<(&'a aitvaras_chat::attachments::Attachments, ChatId)>,
}

/// The proposal `id`, if this chat made it.
fn proposal_line(
    conn: &Connection,
    chat: &str,
    id: Uuid,
) -> Result<Option<ProposalLineView>, StoreError> {
    Ok(aitvaras_store::proposals::get(conn, id)?
        .filter(|proposal| {
            let made_by = proposal.provenance.chat.map(|chat| chat.to_string());
            made_by.as_deref() == Some(chat)
        })
        .map(ProposalLineView::from))
}

impl Context<'_> {
    fn markdown(&self, seq: u64, text: &str) -> Markdown {
        Markdown::parse_at(text, &self.places_at(seq))
    }

    /// Where the row `seq` names its pictures and files from.
    fn places_at(&self, seq: u64) -> Places {
        let worked = self.turns.map(|turns| turns.worked_in(seq));
        self.places.and_worked_in(worked.unwrap_or_default())
    }

    /// The proposal a call made, if this device has it.
    fn proposal(
        &self,
        tool: &str,
        input: &serde_json::Value,
        state: ToolRowState,
        output: &str,
    ) -> Result<Option<ProposalLineView>, StoreError> {
        if self.mirror || !aitvaras_model::is_configuration_proposal_call(tool, input) {
            return Ok(None);
        }
        let Ok(id) = output.trim().parse() else {
            return Ok(None);
        };
        Ok(
            proposal_line(self.conn, &self.chat, id)?.map(|line| ProposalLineView {
                refused: state == ToolRowState::Failed,
                ..line
            }),
        )
    }

    /// A chat's title, also from its copy; `None`: this device doesn't know
    /// the chat.
    fn title(&self, chat: ChatId) -> Result<Option<String>, StoreError> {
        let title = match chats::get(self.conn, chat)? {
            Some(chat) => Some(chat.title),
            None => mirrors::get(self.conn, chat)?.map(|copy| copy.head.title),
        };
        Ok(title.filter(|title| !title.is_empty()))
    }

    fn handed(&self, message: handed::Handed<'_>) -> Result<TranscriptItem, StoreError> {
        let (summary, from, chat, edited) = match message.kind {
            handed::Kind::Continue => ("Continued", None, None, false),
            handed::Kind::Review { of } => match self.title(of)? {
                Some(title) => ("Review of", Some(title), Some(of.to_string()), false),
                None => ("Review of another chat", None, None, false),
            },
            handed::Kind::Findings { by } => match self.title(by)? {
                Some(title) => ("Findings from", Some(title), Some(by.to_string()), false),
                None => ("Findings of a review", None, None, false),
            },
            handed::Kind::Task { parent, edited } => match self.title(parent)? {
                Some(title) => ("Task from", Some(title), Some(parent.to_string()), edited),
                None => ("Task from another chat", None, None, edited),
            },
        };
        let line = message
            .text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty());
        Ok(TranscriptItem::Handed {
            summary: summary.to_owned(),
            from,
            chat,
            line: head(line.unwrap_or_default(), MAX_LINE),
            text: message.text.to_owned(),
            instructions: message.instructions.to_owned(),
            edited,
        })
    }

    fn item(&self, seq: u64, row: &Row) -> Result<TranscriptItem, StoreError> {
        if let Row::User { text, .. } = row
            && let Some(message) = handed::read(text)
        {
            return self.handed(message);
        }
        // Matched by row, not by request ID: a later CLI process can use an
        // ID again, and then only the newest row is the open request.
        let open = self.live.open_request(seq);
        Ok(match row {
            Row::User {
                text,
                accepted,
                attachments,
                into_turn,
                ..
            } => TranscriptItem::User {
                text: text.clone(),
                accepted: *accepted,
                into_turn: *into_turn,
                attachments: attachments
                    .iter()
                    .map(|attachment| {
                        let path = self
                            .attachments
                            .and_then(|(store, chat)| store.original(chat, attachment));
                        AttachmentView::new(attachment, path)
                    })
                    .collect(),
            },
            Row::Assistant {
                text, commentary, ..
            } => {
                let mut answer = self.markdown(
                    seq,
                    match split_lead(text) {
                        Some((_, rest))
                            if self
                                .placed
                                .get(&seq)
                                .is_some_and(|place| place.lead_in_panel) =>
                        {
                            rest
                        }
                        _ => text,
                    },
                );
                // A command runs where the chat is (D39), never from a copy.
                if self.runs {
                    answer.offer_commands();
                }
                TranscriptItem::Assistant {
                    answer,
                    commentary: *commentary,
                }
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
                let memory = memory::line(self.conn, &self.chat, name, input, state, output)?;
                let reason = match state {
                    ToolState::Denied { reason } => Some(reason.clone()),
                    _ => None,
                };
                let state = ToolRowState::of(state, output);
                let full = output;
                let (output, output_cut) = if state == ToolRowState::NotRun {
                    (String::new(), false)
                } else if let Some(steps) = crate::turn_activity::plan_lines(name, input) {
                    tail(&steps, MAX_TOOL_OUTPUT)
                } else {
                    tail(output, MAX_TOOL_OUTPUT)
                };
                TranscriptItem::Tool {
                    name: name.clone(),
                    summary: one_line(name, input),
                    state,
                    reason,
                    output,
                    output_cut,
                    warnings: labels(warnings),
                    flagged: flagged.clone(),
                    memory,
                    files: if self.files_here {
                        crate::turn_activity::call_files(
                            name,
                            input,
                            state == ToolRowState::Succeeded,
                        )
                    } else {
                        Vec::new()
                    },
                    label: label(name, state),
                    proposal: self.proposal(name, input, state, full)?,
                }
            }
            Row::Conversation { message: m } => {
                use aitvaras_model::conversation::{Kind, Status};
                let outgoing = self.chat == m.source.to_string();
                let (direction, other) = if outgoing {
                    ("to", m.draft.chat)
                } else {
                    ("from", m.source)
                };
                let title = self.title(other)?.unwrap_or_else(|| other.to_string());
                if let Some(topic) = m.draft.topic {
                    use aitvaras_model::conversation::{Outcome, Topic};
                    let what = match topic {
                        Topic::Report { outcome } => match outcome {
                            Outcome::Finished => "finished",
                            Outcome::Failed => "failed",
                            Outcome::Silent => "isn't responding",
                            Outcome::UsageLimit => "reached a usage limit",
                            Outcome::Stopped => "was stopped",
                            Outcome::Archived => "was archived",
                            Outcome::Deleted => "was deleted",
                        },
                        Topic::Question { .. } => "has a question",
                        Topic::Proposal { .. } => "proposes a change",
                    };
                    return Ok(TranscriptItem::Conversation {
                        id: m.id.to_string(),
                        summary: format!("{title} {what}"),
                        detail: m.draft.text.clone(),
                        cancellable: false,
                        subchat: Some(other.to_string()),
                    });
                }
                let kind = match m.draft.kind {
                    Kind::Info => "Message",
                    Kind::Request => "Request",
                    Kind::Reply => "Reply",
                };
                let status = match m.status {
                    Status::Queued => "Queued",
                    Status::Delivered => "Delivered",
                    Status::Received => "Received by agent",
                    Status::Cancelled => "Cancelled",
                    Status::Failed => "Failed",
                };
                let reference = m
                    .draft
                    .reply_to
                    .map(|id| format!("In reply to {id}\n"))
                    .unwrap_or_default();
                TranscriptItem::Conversation {
                    id: m.id.to_string(),
                    summary: format!("{kind} {direction} {title}: {}", status.to_lowercase()),
                    detail: format!("{reference}{}", m.draft.text),
                    cancellable: outgoing
                        && !m.dispatched
                        && m.status == Status::Queued
                        && !self.mirror,
                    subchat: Some(other.to_string()),
                }
            }
            Row::Command {
                command, output, ..
            } => TranscriptItem::Command {
                command: command.clone(),
                output: tail(output, MAX_TOOL_OUTPUT).0,
            },
            Row::Card {
                request,
                kind,
                answered,
                decision,
                warnings,
                ..
            } => {
                let settled = answered
                    .then(|| settled(decision.as_ref(), matches!(kind, RequestKind::Plan { .. })));
                let open = open.filter(|open| open.id == request.0);
                let waiting = !answered && open.is_some();
                match kind {
                    RequestKind::Approval { tool, input } => {
                        let card = match open.and_then(|open| open.invocation) {
                            Some(invocation) if !answered => {
                                approvals::by_invocation(self.conn, invocation)?
                            }
                            _ => None,
                        };
                        let detail = serde_json::to_string_pretty(input).unwrap_or_default();
                        TranscriptItem::Approval {
                            request: request.0.clone(),
                            card_id: card.as_ref().map(|card| card.id.to_string()),
                            tool: tool.clone(),
                            summary: one_line(tool, input),
                            detail: head(
                                &detail,
                                if waiting {
                                    MAX_WAITING_DETAIL
                                } else {
                                    MAX_DETAIL
                                },
                            ),
                            warnings: labels(warnings),
                            // Not for a call the reviewer stopped (D33).
                            can_allow_for_project: card
                                .as_ref()
                                .is_some_and(crate::approvals::can_allow),
                            always_command: card
                                .as_ref()
                                .and_then(crate::approvals::always_command),
                            answered: *answered,
                            actionable: waiting
                                && card.as_ref().is_some_and(|card| card.state.is_pending()),
                            reviewing: open
                                .filter(|_| !answered)
                                .and_then(|open| open.reviewing.as_ref())
                                .map(ReviewingView::from),
                            blocked: card.as_ref().and_then(crate::approvals::blocked),
                            unreviewed: card.as_ref().and_then(crate::approvals::unreviewed),
                            label: plain::label(tool, plain::Tense::Plain).map(str::to_owned),
                            settled,
                        }
                    }
                    RequestKind::Plan { text } => TranscriptItem::Plan {
                        request: request.0.clone(),
                        plan: self.markdown(seq, text),
                        answered: *answered,
                        actionable: waiting,
                        settled,
                    },
                    RequestKind::Questions { questions } => TranscriptItem::Questions {
                        request: request.0.clone(),
                        questions: questions.iter().map(QuestionView::from).collect(),
                        answered: *answered,
                        actionable: waiting,
                        settled,
                    },
                }
            }
            Row::Marker(Marker::CaughtUp {
                count,
                how,
                text,
                file,
            }) => TranscriptItem::CaughtUp {
                text: caught_up(*count, how),
                handover: text.clone(),
                file: file.clone(),
            },
            Row::Marker(marker) => {
                let (text, tone) = describe(marker);
                TranscriptItem::Marker { text, tone }
            }
        })
    }
}

/// The resolved line's words and mark (transcript-and-cards.md).
fn settled(decision: Option<&CardDecision>, plan: bool) -> SettledView {
    // Rows from before decisions were kept only know they were answered.
    let how = decision.map_or(Decided::Answered, |decision| decision.how);
    let (words, mark) = match how {
        Decided::Allowed if plan => ("Approved", SettledMark::Yes),
        Decided::Allowed => ("Allowed", SettledMark::Yes),
        Decided::Denied if plan => ("Not approved", SettledMark::No),
        Decided::Denied => ("Denied", SettledMark::No),
        Decided::Answered => ("Answered", SettledMark::Yes),
        Decided::GivenUp => ("No longer waiting", SettledMark::Gone),
    };
    let words = match decision.and_then(|decision| decision.on.as_ref()) {
        Some(on) => format!("{words} on {on}"),
        None => words.to_owned(),
    };
    SettledView { words, mark }
}

/// Whether a row's view can change without the row changing: an
/// unanswered card, or an answer with a local picture that isn't there
/// (yet): agents often write the answer before the file.
fn depends_on_context(row: &Row, item: &TranscriptItem) -> bool {
    matches!(
        row,
        Row::Card {
            answered: false,
            ..
        }
    ) || missing_picture(item)
}

/// Whether a row's view can change without the row: a card, a memory line,
/// or a picture that may still appear inside the chat's folder.
fn may_change(row: &Row, item: &TranscriptItem, places: &Places) -> bool {
    is_memory_line(item)
        || is_proposal_line(item)
        || (depends_on_context(row, item)
            && (matches!(row, Row::Card { .. }) || places.can_change()))
}

/// A memory line shows the memory as it is now: its title, Undo, Erased.
fn is_memory_line(item: &TranscriptItem) -> bool {
    matches!(
        item,
        TranscriptItem::Tool {
            memory: Some(_),
            ..
        }
    )
}

/// A proposal's line shows the answer it got.
fn is_proposal_line(item: &TranscriptItem) -> bool {
    matches!(
        item,
        TranscriptItem::Tool {
            proposal: Some(_),
            ..
        }
    )
}

fn pictures(item: &TranscriptItem) -> impl Iterator<Item = &ImageSource> {
    let markdown = match item {
        TranscriptItem::Assistant { answer, .. } => Some(answer),
        TranscriptItem::Plan { plan, .. } => Some(plan),
        _ => None,
    };
    let blocks = markdown.into_iter().flat_map(|markdown| &markdown.blocks);
    blocks.filter_map(|block| match &block.kind {
        MdBlockKind::Image { source, .. } => Some(source),
        _ => None,
    })
}

fn missing_picture(item: &TranscriptItem) -> bool {
    pictures(item).any(may_turn_up)
}

/// The file of the picture `reference` if the stored row `seq` of a chat
/// here really shows it. All of it is found out from the row again, as for
/// the screen: the asking device only names the picture.
pub(crate) fn picture_in_row(
    conn: &Connection,
    service: &ChatService,
    chat: ChatId,
    seq: u64,
    reference: &str,
) -> Result<Option<std::path::PathBuf>, StoreError> {
    let Some(record) = chats::get(conn, chat)? else {
        return Ok(None);
    };
    let Some(row) = chats::range(conn, chat, seq, seq)?
        .pop()
        .and_then(|stored| serde_json::from_str::<Row>(&stored.json).ok())
    else {
        return Ok(None);
    };
    let mut turns = Turns::default();
    turns.load(
        Some((seq, seq)),
        record.rev,
        record.rows,
        |first, last| chats::range(conn, chat, first, last),
        |since, first, last| chats::changed_since(conn, chat, since, first, last),
    )?;
    let context = Context {
        conn,
        mirror: false,
        files_here: false,
        runs: false,
        chat: chat.to_string(),
        live: &service.live(chat),
        placed: &BTreeMap::new(),
        places: Places::new(service.folder_in(conn, chat, record.project)?).over_mesh(),
        turns: Some(&turns),
        attachments: None,
    };
    let item = drawn(|| context.item(seq, &row))?;
    let shows = pictures(&item).any(
        |source| matches!(source, ImageSource::Elsewhere { reference: there, .. } if there == reference),
    );
    Ok(shows
        .then(|| context.places_at(seq).picture_file(reference))
        .flatten())
}

/// The command, path or query in one line. When the input says nothing: the
/// tool's name, or nothing if the call has plain words of its own.
pub(crate) fn one_line(tool: &str, input: &serde_json::Value) -> String {
    let line = plain::target(tool, input);
    if line.is_empty() && plain::label(tool, plain::Tense::Plain).is_none() {
        tool.to_owned()
    } else {
        line
    }
}

/// The call in plain words, in the tense its state asks for.
pub(crate) fn label(tool: &str, state: ToolRowState) -> Option<String> {
    let tense = match state {
        ToolRowState::Running => plain::Tense::Now,
        ToolRowState::Succeeded => plain::Tense::Done,
        ToolRowState::WaitingForApproval
        | ToolRowState::Failed
        | ToolRowState::Denied
        | ToolRowState::NotRun => plain::Tense::Plain,
    };
    plain::label(tool, tense).map(str::to_owned)
}

/// The last `max` bytes of `text` on a character boundary, and whether
/// anything was cut.
fn tail(text: &str, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text.to_owned(), false);
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    (text[start..].to_owned(), true)
}

fn head(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// "Caught up on 14 messages", and how the handover was made.
fn caught_up(count: u64, how: &aitvaras_agents::transcript::Handover) -> String {
    use aitvaras_agents::transcript::Handover;
    let messages = if count == 1 { "message" } else { "messages" };
    let line = format!("Caught up on {count} {messages}");
    match how {
        Handover::Full => line,
        Handover::Shortened => format!("{line}, shortened"),
        Handover::Summarized(by) => format!("{line}, summarized by {by}"),
    }
}

/// "5-hour limit reached".
pub(crate) fn limit_reached(limit: Option<&str>) -> String {
    format!("{} reached", limit.unwrap_or("Usage limit"))
}

pub(crate) fn describe(marker: &Marker) -> (String, MarkerTone) {
    match marker {
        Marker::CaughtUp { count, how, .. } => (caught_up(*count, how), MarkerTone::Info),
        Marker::Autonomous(reason) => {
            let why = match reason {
                WakeReason::Conversation => "a project message",
                WakeReason::Wakeup => "a wakeup it scheduled",
                WakeReason::Scheduled => "a scheduled task",
                WakeReason::Monitor => "something it watches",
                WakeReason::BackgroundTask => "a background task",
                WakeReason::Unknown => "its own",
            };
            if *reason == WakeReason::Unknown {
                ("Started on its own".into(), MarkerTone::Info)
            } else {
                (format!("Started on its own, for {why}"), MarkerTone::Info)
            }
        }
        Marker::Compacted(_) => ("Context compacted".into(), MarkerTone::Info),
        Marker::Stopped(outcome) => match outcome {
            TurnOutcome::Completed => ("Done".into(), MarkerTone::Info),
            TurnOutcome::Interrupted => ("Stopped by you".into(), MarkerTone::Warning),
            TurnOutcome::UsageLimit { limit, .. } => {
                (limit_reached(limit.as_deref()), MarkerTone::Warning)
            }
            TurnOutcome::Failed(kind) => (
                match kind {
                    FailureKind::SignedOut => "Signed out of the agent",
                    FailureKind::Offline => "Connection lost",
                    FailureKind::Provider => "The provider reported an error",
                    FailureKind::ModelServer => "The model server can't be used right now",
                    FailureKind::Crashed => "Stopped unexpectedly",
                    FailureKind::Protocol => "The agent sent something unexpected",
                    FailureKind::ApiKey => "Signed in with an API key, not a subscription",
                }
                .into(),
                MarkerTone::Error,
            ),
        },
        Marker::Reconnected => (
            "Connection was lost, continued automatically".into(),
            MarkerTone::Info,
        ),
        Marker::StoppedWithoutAnswer => ("Ended without an answer".into(), MarkerTone::Warning),
        Marker::Overlap(text) => (text.clone(), MarkerTone::Info),
        Marker::Notice(text) => (text.clone(), MarkerTone::Warning),
    }
}

/// The rows of a chat here whose request the user can answer now, for its
/// parent (#595): not one the reviewer or the parent has.
pub(crate) fn waiting_rows(
    conn: &Connection,
    service: &ChatService,
    chat: ChatId,
) -> Result<Vec<TranscriptRow>, StoreError> {
    let live = service.live(chat);
    let folder = match chats::get(conn, chat)? {
        Some(record) => service.folder_in(conn, chat, record.project)?,
        None => None,
    };
    let context = Context {
        conn,
        mirror: false,
        files_here: false,
        runs: false,
        chat: chat.to_string(),
        live: &live,
        placed: &BTreeMap::new(),
        // Its pictures show in its own transcript, not in a card elsewhere.
        places: Places::new(folder).elsewhere(),
        turns: None,
        attachments: None,
    };
    let mut rows = Vec::new();
    for open in &live.open_requests {
        let Some(seq) = open
            .seq
            .filter(|_| open.reviewing.is_none() && open.with_parent.is_none())
        else {
            continue;
        };
        for stored in chats::range(conn, chat, seq, seq)? {
            let Ok(row @ Row::Card { .. }) = serde_json::from_str::<Row>(&stored.json) else {
                continue;
            };
            rows.push(TranscriptRow {
                seq,
                item: drawn(|| context.item(seq, &row))?,
                grouped: false,
                details: false,
                activity: None,
            });
        }
    }
    Ok(rows)
}

impl TranscriptScreen {
    fn range(
        &self,
        conn: &Connection,
        first: u64,
        last: u64,
    ) -> Result<Vec<StoredRow>, StoreError> {
        if self.mirror {
            mirrors::range(conn, self.chat, first, last)
        } else {
            chats::range(conn, self.chat, first, last)
        }
    }

    fn changed_since(
        &self,
        conn: &Connection,
        rev: u64,
        first: u64,
        last: u64,
    ) -> Result<Vec<StoredRow>, StoreError> {
        if self.mirror {
            mirrors::changed_since(conn, self.chat, rev, first, last)
        } else {
            chats::changed_since(conn, self.chat, rev, first, last)
        }
    }

    /// The streaming text's patch from what the app holds to `next`.
    fn stream_change(
        &self,
        previous: Option<&StreamShown>,
        next: Option<&StreamShown>,
    ) -> Option<StreamChange> {
        let change = match (previous, next) {
            (None, None) => return None,
            (Some(_), None) => StreamChange::End,
            (Some(previous), Some(next))
                if previous.generation == next.generation
                    && previous.committed <= next.committed =>
            {
                if previous.committed == next.committed && previous.tail == next.tail {
                    return None;
                }
                StreamChange::Grow {
                    committed: self.stream.committed()[previous.committed..next.committed].to_vec(),
                    tail: next.tail.clone(),
                }
            }
            (_, Some(next)) => StreamChange::Start {
                streaming: Streaming {
                    committed: self.stream.committed().to_vec(),
                    tail: next.tail.clone(),
                },
            },
        };
        self.metrics.stream_sent(match &change {
            StreamChange::Start { streaming } => streaming.committed.len() + streaming.tail.len(),
            StreamChange::Grow { committed, tail } => committed.len() + tail.len(),
            StreamChange::End => 0,
        });
        Some(change)
    }

    /// Reads rows and their views; unanswered cards also go into `cards`.
    fn rows(
        &self,
        context: &Context<'_>,
        stored: Vec<StoredRow>,
        cards: &mut BTreeMap<u64, Card>,
    ) -> Result<Vec<TranscriptRow>, StoreError> {
        self.metrics.rows_read(stored.len());
        let mut rows = Vec::with_capacity(stored.len());
        for stored in stored {
            let item = match serde_json::from_str::<Row>(&stored.json) {
                Ok(row) => {
                    let item = drawn(|| context.item(stored.seq, &row))?;
                    if may_change(&row, &item, &context.places) {
                        cards.insert(stored.seq, (row, item.clone()));
                    } else {
                        cards.remove(&stored.seq);
                    }
                    item
                }
                // Written by a newer version, or damaged: show that it's
                // there instead of failing the whole chat.
                Err(_) => {
                    cards.remove(&stored.seq);
                    not_shown()
                }
            };
            let mut row = TranscriptRow {
                seq: stored.seq,
                item,
                grouped: false,
                details: false,
                activity: None,
            };
            row.placed(context.placed.get(&stored.seq));
            rows.push(row);
        }
        Ok(rows)
    }
}

/// One message that can't be drawn doesn't take the chat with it (#576).
fn drawn(
    draw: impl FnOnce() -> Result<TranscriptItem, StoreError>,
) -> Result<TranscriptItem, StoreError> {
    caught_now(draw).unwrap_or_else(|_| Ok(not_shown()))
}

fn not_shown() -> TranscriptItem {
    TranscriptItem::Marker {
        text: "This message can't be shown.".into(),
        tone: MarkerTone::Error,
    }
}

impl Screen for TranscriptScreen {
    type Request = WindowRequest;
    type State = TranscriptState;
    type Patch = TranscriptPatch;

    fn cares(&self, change: Change) -> bool {
        change == Change::Chat(self.chat)
            || change == Change::Approvals
            || change == Change::Memories
            || (change == Change::Chats && self.review.runs())
            // "Suggest next messages", and who reviews.
            || change == Change::Settings
            // An approved proposal waits until its server is set up or deleted.
            || change == Change::McpServers
    }

    fn start_over(&mut self) {
        self.turns = Default::default();
        self.stream.restart();
        self.switch = None;
        self.review = Default::default();
    }

    fn update(
        &mut self,
        store: &Store,
        request: &WindowRequest,
        previous: Option<&TranscriptState>,
        changes: &[Change],
    ) -> Result<(TranscriptState, Vec<TranscriptPatch>), StoreError> {
        let chat = self.chat;
        let memories_changed = changes.contains(&Change::Memories);
        let request = *request;
        store.read(|conn| {
            // An unknown chat shows as empty (the ID came from a list that
            // has since changed).
            let record = if self.mirror {
                mirrors::get(conn, chat)?.map(|m| m.record())
            } else {
                chats::get(conn, chat)?
            };
            let (total, rev, status, unseen) = record
                .as_ref()
                .map_or((0, 0, ChatStatus::Idle, false), |r| {
                    (r.rows, r.rev, r.status, r.unseen)
                });
            // Read after the record: streaming text that was stored in
            // between is dropped below, never shown twice.
            let live = self.service.live(chat);
            // The chat's files are where it runs: not in a copy of another
            // device's chat, and not on a screen served elsewhere.
            let files_here = self.local && !self.mirror;
            let folder = match &record {
                Some(record) if !self.mirror => {
                    self.service.folder_in(conn, chat, record.project)?
                }
                _ => None,
            };
            let mut places = Places::new(folder);
            if self.mirror {
                places = places.elsewhere();
            } else if self.pictures {
                places = places.over_mesh();
            } else if !self.local {
                places = places.elsewhere();
            }
            let range = request.range(total);
            self.turns = {
                let mut turns = std::mem::take(&mut self.turns);
                turns.load(
                    range,
                    rev,
                    total,
                    |first, last| self.range(conn, first, last),
                    |since, first, last| self.changed_since(conn, since, first, last),
                )?;
                turns
            };
            let fresh_text = live.streaming_after == total;
            let reviewing: Vec<u64> = live
                .open_requests
                .iter()
                .filter(|request| request.reviewing.is_some())
                .filter_map(|request| request.seq)
                .collect();
            let stuck = live
                .stuck
                .as_ref()
                .filter(|_| status == ChatStatus::Running)
                .zip(
                    record
                        .as_ref()
                        .and_then(|r| parse_agent(r.running_agent()).ok()),
                )
                .map(|(stuck, agent)| TurnStuck::new(stuck, agent));
            let mut turned_down = BTreeSet::new();
            if !self.mirror {
                for (seq, id) in self.turns.proposals() {
                    let line = proposal_line(conn, &chat.to_string(), id)?;
                    if line.is_some_and(|line| line.turned_down) {
                        turned_down.insert(seq);
                    }
                }
            }
            let workers = if self.mirror {
                Vec::new()
            } else {
                crate::core::workers::load(conn, chat)?
            };
            let drafts = |card: &crate::core::workers::WorkerCard| {
                card.state == crate::core::workers::WorkerState::Draft
            };
            let asks = !self.mirror
                && (workers.iter().any(drafts)
                    || aitvaras_store::proposals::needs_user(conn, chat)?);
            let now = Now {
                asks,
                places: Some(&places),
                turned_down: &turned_down,
                stuck: stuck.as_ref(),
                active: status.is_active(),
                waiting: status == ChatStatus::NeedsYou,
                streaming: if fresh_text { &live.streaming } else { "" },
                thinking: &live.thinking,
                reviewing: &reviewing,
                total,
                files_here,
            };
            let placed = self.turns.place(range, &now);
            let streamed = self.turns.streamed(&now);
            let context = Context {
                conn,
                mirror: self.mirror,
                files_here,
                runs: self.runs && !self.mirror,
                chat: chat.to_string(),
                live: &live,
                placed: &placed,
                places: places.clone(),
                turns: Some(&self.turns),
                attachments: (self.local && !self.mirror)
                    .then(|| (self.service.attachments(), chat)),
            };
            let turn_flow::Loaded {
                queue,
                queue_paused,
                stop,
                next_wakeup_ms,
            } = turn_flow::load(conn, record.as_ref(), Some(&self.service))?;
            let next_live = TranscriptLive {
                state: ChatState::new(status, unseen),
                // A chat that runs elsewhere has its own there.
                context: match record.as_ref().filter(|_| !self.mirror) {
                    Some(record) => Some(ContextGauge::new(meters::get(conn, record)?, &live)),
                    None => None,
                },
                queue,
                workers,
                proposals: if self.mirror {
                    Vec::new()
                } else {
                    aitvaras_store::proposals::shown(conn, chat)?
                        .into_iter()
                        .map(Into::into)
                        .collect()
                },
                automation_paused: record.as_ref().is_some_and(|r| r.automation_paused),
                queue_paused,
                stop,
                next_wakeup_ms,
                reviewing: ToolReviewView::from_live(&live),
                servers: live.servers.iter().map(ServerView::from).collect(),
                handover: None,
                sessions: Vec::new(),
                quiet_since_ms: stuck
                    .as_ref()
                    .filter(|stuck| stuck.kind == StuckKind::Silent)
                    .map(|stuck| stuck.since_ms),
                suggestions: Vec::new(),
                review: None,
                review_offer: None,
            };
            let mut next_live = next_live;
            if live.continues
                && let Some(stop) = &mut next_live.stop
            {
                stop.reason = "Connection lost. Continues automatically".into();
            }
            // Never beside something that waits: a suggestion must not read as
            // the answer to it (D19).
            if let Some(record) = &record
                && !self.mirror
                && record.parent.is_none()
                && status == ChatStatus::Idle
                && !asks
                && next_live.queue.is_empty()
                && next_live.proposals.is_empty()
                && aitvaras_store::settings::value(
                    conn,
                    aitvaras_model::settings::id::SUGGEST_MESSAGES,
                    None,
                )? == true
            {
                next_live.suggestions = self.turns.suggestions(total);
            }
            if let Some(record) = record.as_ref().filter(|_| !self.mirror) {
                let waits = asks || !next_live.queue.is_empty();
                (next_live.review, next_live.review_offer) =
                    self.review.load(conn, record, waits, &places)?;
                let key = (
                    record.rev,
                    record.agent.clone(),
                    record.ran.clone(),
                    record.status,
                );
                if self.switch.as_ref().is_none_or(|(k, _, _)| *k != key) {
                    let handover =
                        aitvaras_chat::handover_state(conn, record)?.map(HandoverView::from);
                    let sessions = aitvaras_chat::backend_sessions(conn, record)?
                        .into_iter()
                        .map(|session| BackendSessionView {
                            agent: crate::ChatAgent::of(session.backend.kind),
                            account: session.backend.name(),
                            new_messages: session.new_messages,
                        })
                        .collect();
                    self.switch = Some((key, handover, sessions));
                }
                if let Some((_, handover, sessions)) = &self.switch {
                    next_live.handover = handover.clone();
                    next_live.sessions = sessions.clone();
                }
            }
            let stream = if !streamed.is_empty() {
                if live.streaming_after != self.stream_after {
                    self.stream.restart();
                    self.stream_after = live.streaming_after;
                }
                let places = context.places_at(total + 1);
                let step = self
                    .stream
                    .update(streamed, |blocks| places.resolve(blocks));
                self.metrics.stream_parsed(step.parsed);
                Some(StreamShown {
                    generation: self.stream.generation(),
                    committed: self.stream.committed().len(),
                    tail: step.tail,
                })
            } else {
                self.stream.clear();
                None
            };

            let steps = match previous {
                Some(previous) => window::plan(previous.range, range),
                None => WindowPlan::Reset,
            };
            let (
                Some(previous),
                WindowPlan::Steps {
                    trim_front,
                    trim_back,
                    prepend,
                    append,
                    kept,
                },
            ) = (previous, steps)
            else {
                let mut cards = BTreeMap::new();
                let rows = match range {
                    Some((first, last)) => {
                        let stored = self.range(conn, first, last)?;
                        self.rows(&context, stored, &mut cards)?
                    }
                    None => Vec::new(),
                };
                let streaming = stream.as_ref().map(|shown| Streaming {
                    committed: self.stream.committed().to_vec(),
                    tail: shown.tail.clone(),
                });
                self.metrics.stream_sent(
                    streaming
                        .as_ref()
                        .map_or(0, |s| s.committed.len() + s.tail.len()),
                );
                let next = TranscriptState {
                    range,
                    total,
                    rev,
                    live: next_live.clone(),
                    cards,
                    placed,
                    stream,
                };
                let newer = next.newer();
                return Ok((
                    next,
                    vec![TranscriptPatch::Reset {
                        rows,
                        total,
                        newer,
                        live: next_live,
                        streaming,
                    }],
                ));
            };
            let mut cards: BTreeMap<u64, Card> = match kept {
                Some((first, last)) => previous
                    .cards
                    .range(first..=last)
                    .map(|(seq, card)| (*seq, card.clone()))
                    .collect(),
                None => BTreeMap::new(),
            };
            let mut patches = Vec::new();
            if trim_front > 0 {
                patches.push(TranscriptPatch::TrimFront {
                    count: trim_front as u32,
                });
            }
            if trim_back > 0 {
                patches.push(TranscriptPatch::TrimBack {
                    count: trim_back as u32,
                });
            }

            // Rows both windows hold: those stored since, then cards whose
            // buttons changed.
            let mut updated: Vec<TranscriptRow> = Vec::new();
            if let Some((first, last)) = kept {
                if rev != previous.rev {
                    let stored = self.changed_since(conn, previous.rev, first, last)?;
                    updated = self.rows(&context, stored, &mut cards)?;
                }
                let done: BTreeSet<u64> = updated.iter().map(|row| row.seq).collect();
                let mut settled = Vec::new();
                for (seq, (row, item)) in cards.iter_mut() {
                    // A missing picture can only appear after a stored row
                    // changed (a tool wrote it) or the turn moved on, and a
                    // memory line only after a memory changed: not on every
                    // streaming frame.
                    let card = matches!(row, Row::Card { .. });
                    let moved = rev != previous.rev || next_live.state != previous.live.state;
                    let refresh = if is_memory_line(item) {
                        memories_changed
                    } else if is_proposal_line(item) {
                        true
                    } else {
                        card || moved
                    };
                    if done.contains(seq) || !refresh {
                        continue;
                    }
                    let fresh = context.item(*seq, row)?;
                    if !may_change(row, &fresh, &context.places) {
                        settled.push(*seq);
                    }
                    if fresh != *item {
                        *item = fresh.clone();
                        let mut row = TranscriptRow {
                            seq: *seq,
                            item: fresh,
                            grouped: false,
                            details: false,
                            activity: None,
                        };
                        row.placed(placed.get(seq));
                        updated.push(row);
                    }
                }
                for seq in settled {
                    cards.remove(&seq);
                }
                // Rows that moved into or out of a panel, and panels that
                // changed.
                let done: BTreeSet<u64> = updated.iter().map(|row| row.seq).collect();
                let ordinary = Placement::default();
                for seq in first..=last {
                    let before = previous.placed.get(&seq).unwrap_or(&ordinary);
                    let after = placed.get(&seq).unwrap_or(&ordinary);
                    if before != after && !done.contains(&seq) {
                        let stored = self.range(conn, seq, seq)?;
                        updated.extend(self.rows(&context, stored, &mut cards)?);
                    }
                }
                updated.sort_by_key(|row| row.seq);
            }
            if !updated.is_empty() {
                patches.push(TranscriptPatch::Update { rows: updated });
            }
            if let Some((first, last)) = prepend {
                let stored = self.range(conn, first, last)?;
                patches.push(TranscriptPatch::Prepend {
                    rows: self.rows(&context, stored, &mut cards)?,
                });
            }
            if let Some((first, last)) = append {
                let stored = self.range(conn, first, last)?;
                patches.push(TranscriptPatch::Append {
                    rows: self.rows(&context, stored, &mut cards)?,
                });
            }

            let next = TranscriptState {
                range,
                total,
                rev,
                live: next_live,
                cards,
                placed,
                stream,
            };
            if total != previous.total || next.newer() != previous.newer() {
                patches.push(TranscriptPatch::Counts {
                    total,
                    newer: next.newer(),
                });
            }
            if next.live != previous.live {
                patches.push(TranscriptPatch::Live {
                    live: next.live.clone(),
                });
            }
            if let Some(change) = self.stream_change(previous.stream.as_ref(), next.stream.as_ref())
            {
                patches.push(TranscriptPatch::Stream { change });
            }
            Ok((next, patches))
        })
    }

    fn deliver(&self, patches: Vec<TranscriptPatch>) {
        self.listener.on_patches(patches);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_that_panics_while_drawn_is_said_to_be_there() {
        assert_eq!(drawn(|| panic!("quoted chat text")).unwrap(), not_shown());
        assert!(drawn(|| Err(StoreError::Closed)).is_err());
    }

    #[test]
    fn the_live_state_shows_each_gateway_call_under_review() {
        use aitvaras_chat::reviewer::Stage;
        use aitvaras_chat::{Reviewing, ToolReview};
        let review = |key, title: &str, stage, started_ms| ToolReview {
            key,
            tool: format!("tool_{key}"),
            title: title.into(),
            reviewing: Reviewing { stage, started_ms },
        };
        let live = Live {
            reviewing_tools: vec![
                review(1, "Save a memory", Stage::Quick, 10),
                review(2, "Add an event", Stage::Reasoned, 20),
            ],
            ..Live::default()
        };
        assert_eq!(
            ToolReviewView::from_live(&live),
            [
                ToolReviewView {
                    title: "Save a memory".into(),
                    reviewing: ReviewingView {
                        stage: ReviewStage::Quick,
                        started_ms: 10,
                    },
                },
                ToolReviewView {
                    title: "Add an event".into(),
                    reviewing: ReviewingView {
                        stage: ReviewStage::Reasoned,
                        started_ms: 20,
                    },
                },
            ]
        );
        assert!(ToolReviewView::from_live(&Live::default()).is_empty());
    }

    #[test]
    fn output_is_cut_from_the_front_on_a_character_boundary() {
        assert_eq!(tail("abc", 5), ("abc".into(), false));
        assert_eq!(tail("abcdef", 3), ("def".into(), true));
        // "é" is two bytes; a cut inside it moves past it.
        assert_eq!(tail("aéb", 2), ("b".into(), true));
        assert_eq!(head("aéb", 2), "a…");
    }

    #[test]
    fn one_line_drops_the_tool_name() {
        let input = serde_json::json!({"command": "ls  -la"});
        assert_eq!(one_line("Bash", &input), "ls -la");
        assert_eq!(one_line("Bash", &serde_json::Value::Null), "Bash");
        let search = serde_json::json!({"mode": "standard", "query": "tomatoes"});
        assert_eq!(one_line("WebSearch", &search), "tomatoes");
        // A search that just started has no query yet.
        let empty = serde_json::json!({"query": ""});
        assert_eq!(one_line("web_search", &empty), "");
    }

    #[test]
    fn only_a_call_that_worked_is_in_the_past() {
        for (state, words) in [
            (ToolRowState::Running, "Searching the web"),
            (ToolRowState::Succeeded, "Searched the web"),
            (ToolRowState::Failed, "Search the web"),
            (ToolRowState::Denied, "Search the web"),
            (ToolRowState::NotRun, "Search the web"),
            (ToolRowState::WaitingForApproval, "Search the web"),
        ] {
            assert_eq!(label("WebSearch", state).as_deref(), Some(words));
        }
        assert_eq!(label("Bash", ToolRowState::Succeeded), None);
    }
}

#[cfg(test)]
mod tool_state_tests {
    use super::*;

    /// S2: a call the turn stopped before it ran has one status, not a
    /// failure plus the cancel text.
    #[test]
    fn a_cancelled_call_is_not_run_and_not_failed() {
        let cancelled = aitvaras_policy::CallResult::Cancelled.message_for_agent();
        assert_eq!(
            ToolRowState::of(&ToolState::Failed, &cancelled),
            ToolRowState::NotRun
        );
        assert_eq!(
            ToolRowState::of(&ToolState::Failed, &format!("{cancelled}\n")),
            ToolRowState::NotRun
        );
        assert_eq!(
            ToolRowState::of(&ToolState::Failed, "exit 1"),
            ToolRowState::Failed
        );
        assert_eq!(
            ToolRowState::of(&ToolState::Succeeded, &cancelled),
            ToolRowState::Succeeded,
            "only a failure can be a cancel"
        );
    }
}

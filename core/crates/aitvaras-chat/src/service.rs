//! Running chats: sessions, the event loop and the stored transcript.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_agents::transcript::{CardDecision, Decided, Marker, Row, RowTimes, Transcript};
use aitvaras_agents::{
    Agent, AgentEvent, AgentKind, Answer, AttachmentRef, FailureKind, InputId, RequestId,
    RequestKind, SessionStart, ToolStatus, TurnInput, TurnOrigin, TurnOutcome, WakeReason,
};
use aitvaras_contain::{caught, lock, supervised};
use aitvaras_model::{
    AllowedCommand, CardId, CardState, ChatId, CommandWarning, IdSource, InvocationId, Mode,
    ProjectId, Provenance, Tool, Trigger,
};
use aitvaras_policy::{
    CallResult, CallReview, Engine, FullAccess, PolicyError, Review, ToolCall, Verdict, decide,
    reviews,
};
use aitvaras_store::activity::NewActivity;
use aitvaras_store::chats::{self, ChatRecord, ChatStatus, NewChat};
use aitvaras_store::restricted::Mark;
use aitvaras_store::subchats::{ParentState, lower};
use aitvaras_store::turns::{self, AttemptKind, TriggerKind};
use aitvaras_store::{Change, Store, StoreError, approvals, drafts, meters, moves, ops, usage};
use aitvaras_tools::{CallState, LaunchConnection};
use tokio::runtime::Handle;
use tokio::sync::{broadcast, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::attachments::{AttachmentError, Attachments, NATIVE};
use crate::bridge::{
    AgentApproval, ApprovalGate, Backend, Judged, Listed, Moved, agent_name, agent_title,
    command_warnings, definition, is_command, listed_commands, moves_shell,
};
use crate::edit_audit::{self, EditAudit};
use crate::gateway::{ChatLaunch, failed_to_connect, missing_notice};
use crate::launcher::{LaunchMode, Launched, Launcher};
use crate::title::{
    EditLabel, LabelEdit, has_title_text, local_name, name_prompt, parse_name, placeholder_title,
};

/// Aitvaras's own tools here that ask every time.
pub(crate) fn tools_that_always_ask() -> impl Iterator<Item = aitvaras_model::ToolDefinition> {
    changes::definitions()
        .into_iter()
        .chain([restricted::question_definition()])
        .filter(|tool| tool.always_asks)
}

mod automation;
mod changes;
pub(crate) use changes::own_branch;
mod code;
pub use code::CodeHere;
mod explain;
mod mail;
mod overlap;
mod pulse;
mod reconnect;
mod reviews;
pub use reviews::{NEEDS_LOCAL_REVIEWER, files_changed, reviewer_of};
mod restricted;
mod setup;
mod steer;
mod stop;
pub use restricted::{SENSITIVE_TOOL, SensitiveQuestion};
mod worktrees;
pub use overlap::Sibling;
pub use pulse::{Stuck, StuckKind};

pub use changes::{
    COMMIT_TOOL, Changes, DISCARD_TOOL, PULL_REQUEST_TOOL, PUSH_TOOL, ordered as ordered_files,
};
pub use worktrees::{BRANCH_PREFIX, Disagreement, RunningChat, WorktreeRemoval, short_id};

/// How a chat starts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartOptions {
    /// The new chat's ID; `None` makes one.
    pub id: Option<ChatId>,
    /// `None` takes the project's mode.
    pub mode: Option<Mode>,
    /// Work in a worktree of its own (git projects only).
    pub worktree: bool,
    /// Staged attachments for the first message
    /// ([`ChatService::stage_attachment`]).
    pub attachments: Vec<uuid::Uuid>,
    /// The model; `None` takes the project's last choice, else the CLI's
    /// default model (#282).
    pub model: Option<String>,
    /// The effort; `None` takes the project's last choice.
    pub effort: Option<String>,
    /// The mark of the chat its first message comes from: this one gets it
    /// too, and doesn't start on a model that isn't allowed that text.
    pub mark: Mark,
    /// The user starts it as a subchat of this chat, which is on this device.
    pub parent: Option<ChatId>,
    /// It reviews its parent's changes and has this title: a chat that only
    /// reads (chat.md, "Review with fresh eyes").
    pub review: Option<String>,
}

/// The chat a new subchat stands under.
#[derive(Clone, Debug)]
pub struct Under {
    pub parent: ChatId,
    /// Its device and what counts of it there; `None`: it is here.
    pub at: Option<(String, ParentState)>,
    /// The user changed its task on the start card.
    pub edited: bool,
}

/// A message not sent yet (chat.md, "Drafts").
#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    pub place: drafts::Place,
    pub text: String,
    /// Staged, so they can be sent.
    pub attachments: Vec<AttachmentRef>,
    /// What the user picked for a new chat, as it was saved.
    pub pick: Option<String>,
}

/// Without what was typed: it never belongs in a log.
impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Draft")
            .field("place", &self.place)
            .field("attachments", &self.attachments.len())
            .finish_non_exhaustive()
    }
}

mod flow;
mod models;
mod subchats;
mod switch;
pub use explain::Explains;
pub use models::{ModelState, model_state, newer, newer_for, pin_choice, pin_default};
pub use subchats::wakes_parent;
pub use switch::{
    BackendSession, HandoverAnswer, HandoverCard, HandoverState, Returned, backend_sessions,
    handover_state,
};

use flow::{Attaching, Opening, TurnStart};
pub use flow::{CONTINUE_TEXT, QueueHold, SendTiming, Sent};

/// Live tool output and other frequent changes are stored at most this
/// often; everything else is stored at once.
const FLUSH_EVERY: Duration = Duration::from_millis(100);

// Both shipped adapters route this through their native compaction protocol.
const COMPACT_COMMAND: &str = "/compact";

/// Longest message, in bytes.
pub const MAX_MESSAGE_BYTES: usize = 256 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ChatError {
    #[error("no such {0}")]
    NotFound(&'static str),
    #[error("a turn is running; stop it or wait until it ends")]
    Busy,
    #[error("the chat is moving to another device")]
    Moving,
    /// Continue, Retry or Continue with… on a row that isn't the chat's
    /// last stop (a newer turn ran, or nothing stopped).
    #[error("this turn can't be continued any more")]
    NotStopped,
    #[error("{0}")]
    Invalid(String),
    /// Git's state disagrees with what Aitvaras recorded for the chat; the
    /// user accepts git's state before the action runs.
    #[error("{0}")]
    GitState(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// What a chat shows besides its stored rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Live {
    /// Text streaming in before its message completes.
    pub streaming: String,
    /// Streaming text belongs right after this many rows. A screen shows it
    /// only while the stored transcript has exactly this many rows, so it
    /// never shows the text twice (as streaming text and as the stored row).
    pub streaming_after: u64,
    /// The end of the reasoning summary streaming in between actions.
    pub thinking: String,
    /// Requests (approvals, plans, questions) the agent waits on.
    pub open_requests: Vec<OpenRequest>,
    /// Calls through Aitvaras's gateway the Auto reviewer judges (D33).
    pub reviewing_tools: Vec<ToolReview>,
    /// The servers its agent started that run now (`run_with_ports`, D31).
    pub servers: Vec<aitvaras_tools::ports::RunningServer>,
    /// Prompt text sent by Aitvaras since the last compaction, in UTF-8 bytes.
    pub added_context_bytes: u64,
    pub compact_queued: bool,
    pub compacting: bool,
    /// The running turn doesn't get on.
    pub stuck: Option<Stuck>,
    /// A lost connection ended the turn, and the chat goes on by itself.
    pub continues: bool,
}

/// A request the agent waits on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRequest {
    /// The agent's ID for it. Unique only within one CLI process: Codex
    /// numbers its requests from 0 in every process.
    pub id: String,
    /// The transcript row that shows it.
    pub seq: Option<u64>,
    /// For an approval, the policy call behind its card. Each request gets
    /// a new one, so a request ID used again by a later process never
    /// meets an earlier card, grant decision or activity entry.
    pub invocation: Option<InvocationId>,
    /// While the Auto reviewer judges it (D33): the row says "Reviewing…"
    /// with the stage and the time so far, and the chat doesn't wait for
    /// the user until a card appears.
    pub reviewing: Option<Reviewing>,
    /// While a subchat's parent has this question (#595): the user can
    /// answer it, but the chat doesn't wait for them yet.
    pub with_parent: Option<Uuid>,
    /// What was answered, until the agent takes it.
    pub(crate) decision: Option<CardDecision>,
    /// For an approval: whether the policy let it through.
    pub(crate) gate: Option<Arc<ApprovalGate>>,
}

/// The Auto reviewer at work on one call through Aitvaras's gateway (D33).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolReview {
    /// Tells calls of the same tool apart.
    pub key: u64,
    /// The tool's name in the policy: `server__tool` for a server the user
    /// added, the plain name for Aitvaras's own. The CLI shows it after its
    /// prefix (`mcp__aitvaras__`).
    pub tool: String,
    /// What the user sees for the tool, such as "Save a memory".
    pub title: String,
    pub reviewing: Reviewing,
}

/// The Auto reviewer at work on one request (D33).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reviewing {
    pub stage: aitvaras_review::Stage,
    /// When the review began, in Unix milliseconds.
    pub started_ms: u64,
}

impl Live {
    /// Whether an open request waits for the user: any but one the Auto
    /// reviewer is still judging (D33) or a parent chat has (#595).
    pub fn asks_the_user(&self) -> bool {
        self.open_requests
            .iter()
            .any(|open| open.reviewing.is_none() && open.with_parent.is_none())
    }

    /// The parent doesn't have the question any more. False when it isn't
    /// open.
    fn leave_to_user(&mut self, ask: Uuid) -> bool {
        let open = self
            .open_requests
            .iter_mut()
            .find(|open| open.with_parent == Some(ask));
        open.map(|open| open.with_parent = None).is_some()
    }

    /// The open request a transcript row shows, if it is still open.
    pub fn open_request(&self, seq: u64) -> Option<&OpenRequest> {
        self.open_requests.iter().find(|r| r.seq == Some(seq))
    }
}

/// What the chat service needs to know about the device it runs on.
#[async_trait::async_trait]
pub trait TurnContext: Send + Sync {
    async fn siblings(&self, _project: ProjectId, _chat: ChatId) -> Vec<Sibling> {
        Vec::new()
    }
    /// This device's mesh ID (hex), once it has one.
    fn device(&self) -> Option<String>;
    /// The fact line every turn starts with (agents.md, "Where the agent
    /// runs"): this device, its OS, the project's folder and the devices
    /// online. Built only from facts.
    fn facts(&self, folder: &std::path::Path) -> Option<String>;
    /// Whether the project's files are on this device. A chat is about to
    /// start, so missing ones are fetched.
    async fn code(&self, _project: ProjectId) -> CodeHere {
        CodeHere::Yes
    }
}

/// How long the run that names a chat may take.
const NAMING_TIMEOUT: Duration = Duration::from_secs(60);
/// How long "Stop and Delete" waits for the turn to end.
pub const STOPS_WITHIN: Duration = Duration::from_secs(20);

/// One chat with its in-memory transcript and, while one runs, its agent.
struct Session {
    chat: ChatId,
    project: ProjectId,
    /// A review ([`ChatRecord::reads_only`]).
    reads_only: bool,
    kind: AgentKind,
    /// The account it runs on, with [`Session::kind`].
    backend: Backend,
    state: tokio::sync::Mutex<SessionState>,
    live: Mutex<Live>,
    pulse: Mutex<pulse::Pulse>,
    /// A turn began: the event loop watches its pulse from now on.
    began: tokio::sync::Notify,
    agent: Mutex<Option<Arc<dyn Agent>>>,
    /// The mode the running agent was started in. A turn after the user
    /// changed it starts the agent again (resuming its session), so a new
    /// mode and sandbox apply at the next turn (D14, D31).
    launched: Mutex<Option<LaunchMode>>,
    /// The mode the chat's calls are decided in now
    /// ([`ChatService::follow_mode`]).
    mode: Mutex<LiveMode>,
    /// The model and effort the agent was last started with. A turn after
    /// they changed starts the agent again, resuming (#282). Kept when it
    /// ends: naming the chat runs on them too.
    launched_model: Mutex<Option<(String, String)>>,
    /// The process began a new CLI session and took no message yet. The CLI
    /// may have named the session, but has no conversation to resume.
    untouched: AtomicBool,
    /// [`Launched::local`] of the running agent.
    launched_local: AtomicBool,
    /// Stop and continue is at work.
    stopping: AtomicBool,
    /// The project instructions the running agent was started with. A turn
    /// after they changed starts it again, resuming.
    launched_instructions: Mutex<String>,
    /// The hosts the user had allowed in the project when the running agent
    /// started (D31). A turn after they changed starts it again, resuming.
    launched_hosts: Mutex<Vec<String>>,
    /// Whether the running agent was started with a search service (#515).
    /// Pi reads its tools once, so a turn after one was set up or removed
    /// starts it again, resuming.
    launched_search: AtomicBool,
    /// Whether it was offered the tool to propose changes (D16).
    launched_proposes: AtomicBool,
    /// The program it was started from ([`Launcher::runs`]).
    launched_program: Mutex<Option<PathBuf>>,
    /// The running agent's access to Aitvaras's tools; `None` without it.
    tools: Mutex<Option<Tools>>,
    /// The folder the running agent works in.
    cwd: Mutex<Option<PathBuf>>,
    /// The project's folder this launch works in, itself or as a worktree
    /// of it: what the project's list of commands holds for (#543). `None`
    /// where that isn't certain, and then no entry counts.
    list_folder: Mutex<Option<String>>,
    /// Canonical folder passed to the CLI, even for a symlinked project.
    launch_root: Mutex<Option<PathBuf>>,
    turn_branch: Mutex<Option<String>>,
    mail: Mutex<Option<(InputId, Vec<aitvaras_model::conversation::Message>)>>,
    overlaps: Mutex<overlap::Overlaps>,
    hook_token: Mutex<Option<Arc<()>>>,
    shell: Mutex<Shell>,
    /// The fact line's note when the chat works in a worktree.
    worktree_note: Mutex<Option<String>>,
    /// The hooks folder inside the working tree as the previous turn ended
    /// (or the first began), to say when a hook there was created or
    /// changed since (#227).
    hooks: Mutex<Vec<crate::git::HooksSnapshot>>,
    /// The agent's event loop, ended at shutdown.
    events: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Approval requests waiting on the policy, to stop them with the turn.
    approvals: Mutex<PendingApprovals>,
    /// Counts turns started and stops. A turn whose number is no longer
    /// current was stopped (or replaced) and sends nothing.
    turn: AtomicU64,
    /// Ends the wait for a model of the launch that runs now
    /// ([`ChatLaunch::stopped`]).
    launch_stopped: Mutex<CancellationToken>,
    /// The message of a turn whose agent wasn't given it yet.
    unsent: Mutex<Option<InputId>>,
    /// Ends the project's setup command, when it runs now.
    setup_stopped: Mutex<CancellationToken>,
    /// Held while it runs, so it runs once at a time.
    setting_up: tokio::sync::Mutex<()>,
    /// Held while the agent starts, so one chat never starts two.
    launching: tokio::sync::Mutex<()>,
    /// Held from Send's status check until the turn is marked running, so
    /// two Sends at once start one turn.
    sending: Arc<tokio::sync::Mutex<()>>,
    /// `ScheduleWakeup` calls waiting for their result, by call ID: a
    /// wake-up is stored only once the CLI accepted it.
    wakeup_calls: Mutex<HashMap<String, serde_json::Value>>,
    /// Reviews of calls that ran in Full access (D33) running at once, so a
    /// burst of commands doesn't start a reviewer run for each together.
    flag_reviews: Arc<tokio::sync::Semaphore>,
    /// Held while the chat gets the name its agent didn't give it.
    naming: tokio::sync::Mutex<()>,
    /// Ends that run: the chat was deleted, moved or got another agent, or
    /// the app quits.
    naming_ended: CancellationToken,
    /// The agent was asked to name the chat. Asking again would start it
    /// anew for the call's grant, so [`ChatService::name_if_pending`] does
    /// the rest.
    title_offered: AtomicBool,
    /// The stored wake-ups the running CLI process set, which it fires
    /// itself. Cleared when another process starts: that one never fires
    /// them, so the core does.
    own_wakeups: Mutex<HashSet<uuid::Uuid>>,
    /// The "Caught up" line of a switch's handover, stored with the next
    /// turn that carries it (#282).
    caught_up: Mutex<Option<Marker>>,
    /// The catch-up that went out with this input, until the provider
    /// acknowledges it.
    catch_up_sent: Mutex<Option<(InputId, String)>>,
    /// Messages the running agent was given during its turn and hasn't read
    /// ([`steer`]). They stay in the queue until it has.
    steered: Mutex<HashMap<InputId, steer::Steered>>,
    /// Those of them the CLI goes on with after the turn that ends now.
    carried: Mutex<Vec<InputId>>,
    /// Held while a message goes to the running agent or is taken back, and
    /// while its turn ends, so that none of them is sent twice.
    steering: Arc<tokio::sync::Mutex<()>>,
    /// Messages may wait that the running turn can take.
    steer_waits: AtomicBool,
}

/// What the user chose with the mode picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModeChoice {
    Mode(Mode),
    FullAccess { open: bool },
    EndFullAccess,
}

/// A chat's mode as its calls see it, with the end of its Full access.
#[derive(Clone, Copy, Debug, PartialEq)]
struct LiveMode {
    mode: Mode,
    /// Full access counts only before this time.
    until: Option<u64>,
    after: Mode,
    /// The chat's next process runs inside the sandbox.
    sandboxed: bool,
    /// A subchat never has more than its parent, whatever the time.
    parent: Option<ParentState>,
}

impl LiveMode {
    fn of(record: &ChatRecord) -> Self {
        LiveMode {
            mode: record.mode,
            until: (record.mode == Mode::FullAccess && !record.full_access_open)
                .then(|| record.full_access_until_ms.unwrap_or(0)),
            after: record.mode_after_full_access(),
            sandboxed: record.sandboxed(),
            parent: record.parent.as_ref().map(|parent| parent.state),
        }
    }

    fn at(self, now_ms: u64) -> Mode {
        let own = match self.until {
            Some(until) if now_ms >= until => self.after,
            _ => self.mode,
        };
        self.capped(own, now_ms)
    }

    fn capped(self, mode: Mode, now_ms: u64) -> Mode {
        match self.parent {
            Some(parent) => lower(mode, parent.mode_at(now_ms)),
            None => mode,
        }
    }

    /// The same once Full access, its own and its parent's, is over.
    fn without_full_access(mut self) -> Self {
        if self.mode == Mode::FullAccess {
            (self.mode, self.until) = (self.after, None);
        }
        if let Some(parent) = &mut self.parent
            && parent.mode == Mode::FullAccess
        {
            (parent.until_ms, parent.open) = (None, false);
            parent.mode = parent.mode_at(u64::MAX);
        }
        self
    }

    /// When a parent's Full access ends, and what its subchats have at most
    /// then.
    fn limit(self) -> Option<(u64, Mode)> {
        let parent = self.parent?;
        let until = parent
            .until_ms
            .filter(|_| parent.mode == Mode::FullAccess)?;
        Some((until, parent.mode_at(u64::MAX)))
    }
}

/// One launch's access to the MCP gateway. Dropping it ends the launch's
/// token, socket and calls.
struct Tools {
    connection: LaunchConnection,
    /// [`Launched::told_tools`].
    told: bool,
    /// What each call runs under: the launch's mode and the current turn.
    state: watch::Sender<CallState>,
    /// The chat already said that the CLI couldn't connect.
    said_missing: bool,
    /// Shows the chat as waiting while a tool's card is open.
    cards: tokio::task::AbortHandle,
}

impl Drop for Tools {
    fn drop(&mut self) {
        self.cards.abort();
    }
}

/// Whether the agent's shell left the project folder.
#[derive(Debug, Default)]
struct Shell {
    moved: Moved,
    /// Where each running call leaves it.
    calls: HashMap<String, Moved>,
    /// Several calls ran at once, so where one started isn't known.
    overlap: bool,
}

impl Shell {
    /// Whether a call that starts now may run elsewhere: one still running
    /// may move the shell before it.
    fn maybe_moved(&self) -> bool {
        self.moved.maybe || self.calls.values().any(|moved| moved.maybe)
    }
}

#[derive(Debug, Default)]
struct PendingApprovals {
    accepting: bool,
    calls: HashMap<RequestId, PendingApproval>,
}

/// How many calls that ran in Full access one chat reviews at once (D33).
const FLAG_REVIEWS: usize = 2;

/// The folder as the sandbox knows it.
async fn real_folder(folder: &std::path::Path) -> Result<PathBuf, String> {
    let path = folder.to_owned();
    tokio::task::spawn_blocking(move || aitvaras_sandbox::real_path(&path))
        .await
        .ok()
        .flatten()
        .ok_or_else(|| format!("{} can't be opened.", folder.display()))
}

/// The activity entry's mark for a call the reviewer would have stopped.
pub const FLAGGED: &str = "The reviewer would have stopped this";

/// A call that ran in Full access, as its warning names it (D33).
struct Flag {
    /// The agent's call ID, for the mark on its row; `None` for a call
    /// through the gateway, whose row is the CLI's.
    call: Option<String>,
    /// As the activity log names it, such as `claude.Bash`.
    tool: String,
    risk: aitvaras_model::Risk,
    summary: String,
    /// A memory call: the reviewer's reason may quote the memory, which
    /// isn't kept outside it (D20).
    memory: bool,
}

/// One agent request as the policy runs it: the call, the tool whose run
/// answers Allow, and the reviewer for a change in Auto (D33).
struct PolicyCall {
    approval: Arc<AgentApproval>,
    call: ToolCall,
    review: Option<Arc<dyn CallReview>>,
    /// It runs without a card or a review.
    runs: bool,
}

#[derive(Clone, Debug)]
struct PendingApproval {
    invocation: InvocationId,
    gate: Arc<ApprovalGate>,
}

struct SessionState {
    /// Rows written since this session started. Older rows stay as stored.
    transcript: Transcript,
    /// Stored rows before the transcript's first row.
    base: u64,
    /// Rows whose last write failed; written again with the next change.
    unsaved: BTreeSet<usize>,
    /// Queued messages the agent read inside the turn: they leave the queue
    /// in the write that stores their rows.
    read: Vec<Uuid>,
    /// When each row of the transcript was first stored.
    started: HashMap<usize, u64>,
    /// Retain the displayed summary through later writes of the same tool.
    thinking: HashMap<usize, String>,
    /// Summaries may quote a redacted call or its result for the rest of the turn.
    private_thinking: bool,
    /// The row that got the newest summary.
    thought: Option<usize>,
    /// First row, input and permission mode for the active turn.
    edit_turn: Option<EditAudit>,
    /// Finished rollups are retried with any pending transcript writes.
    unsaved_activity: Option<PendingEditLog>,
}

impl SessionState {
    fn apply_with_summary(&mut self, event: &AgentEvent, summary: String) {
        if let AgentEvent::ToolStarted {
            name: tool, input, ..
        }
        | AgentEvent::Request {
            kind: RequestKind::Approval { tool, input },
            ..
        } = event
        {
            let private = aitvaras_model::is_memory_call(tool, input)
                || aitvaras_model::history_call(tool, input).is_some()
                || aitvaras_model::is_configuration_proposal_call(tool, input);
            // Calls sent in one message share its thinking, which went to the
            // first one's row (#682).
            if private
                && summary.is_empty()
                && let Some(index) = self.thought.take()
                && self.thinking.remove(&index).is_some()
            {
                self.unsaved.insert(index);
            }
            self.private_thinking |= private;
        }
        let before = self.transcript.rows().len();
        self.transcript.apply(event);
        let rows = self.transcript.rows();
        if self.private_thinking || summary.is_empty() {
            return;
        }
        if matches!(event, AgentEvent::PlanUpdated { .. })
            && let Some(index) = self.transcript.plan_index()
        {
            // Keep the bounded tail across updates, even when only the
            // summary changed and the plan's steps stayed the same.
            let previous = self.thinking.entry(index).or_default();
            if !previous.is_empty() {
                previous.push(' ');
            }
            think(previous, &summary);
            self.unsaved.insert(index);
            self.thought = Some(index);
        } else if rows.len() > before
            && matches!(
                rows.last(),
                Some(Row::Tool { .. } | Row::Assistant { .. } | Row::Card { .. })
            )
        {
            self.thinking.insert(rows.len() - 1, summary);
            self.thought = Some(rows.len() - 1);
        }
    }
}

#[derive(Clone)]
struct PendingEditLog {
    entries: Vec<NewActivity>,
    status: Option<ChatStatus>,
    /// For the chat's parent, if it has one.
    report: Option<subchats::TurnReport>,
}

impl Session {
    /// The model its agent runs on, for the reviewer and the naming run;
    /// empty for the CLI's default.
    fn model(&self) -> String {
        lock(&self.launched_model)
            .as_ref()
            .map(|(model, _)| model.clone())
            .unwrap_or_default()
    }

    fn agent(&self) -> Option<Arc<dyn Agent>> {
        lock(&self.agent).clone()
    }

    fn live(&self) -> Live {
        let mut snapshot = lock(&self.live).clone();
        // Streaming replaces the summary on screen. Keep it in the
        // session until the completed message supplies its row number.
        if !snapshot.streaming.is_empty() {
            snapshot.thinking.clear();
        }
        if let Some(tools) = lock(&self.tools).as_ref() {
            snapshot.servers = tools.connection.registration().servers();
        }
        snapshot
    }

    /// The mode its calls are decided in now. A turn left outside the
    /// sandbox is never in Full access, also when the user has picked that
    /// for the agent that comes next.
    fn call_mode(&self, now_ms: u64) -> Mode {
        let live = *lock(&self.mode);
        if live.mode == Mode::FullAccess && live.sandboxed && self.runs_outside() {
            return live.capped(live.after, now_ms);
        }
        live.at(now_ms)
    }

    /// The running agent has no sandbox.
    fn runs_outside(&self) -> bool {
        lock(&self.launched).is_some_and(|launched| !launched.sandboxed())
    }

    fn is_current(&self, turn: u64) -> bool {
        self.turn.load(Ordering::SeqCst) == turn
    }

    /// The warnings for a tool call of this chat's agent (D30).
    fn warnings(&self, tool: &str, input: &serde_json::Value) -> Vec<CommandWarning> {
        let cwd = lock(&self.cwd).clone();
        let shell = lock(&self.shell);
        let moved = Moved {
            seen: shell.moved.seen,
            maybe: shell.maybe_moved(),
        };
        drop(shell);
        command_warnings(self.kind, tool, input, cwd.as_deref(), moved)
    }

    /// What one request of this chat's agent is, for the policy (D14).
    fn judge(&self, tool: &str, input: &serde_json::Value) -> Judged {
        let cwd = lock(&self.cwd).clone();
        let moved = lock(&self.shell).maybe_moved();
        crate::bridge::judge(self.kind, tool, input, cwd.as_deref(), moved)
    }

    fn shell_started(&self, call: &str, tool: &str, input: &serde_json::Value) {
        let cwd = lock(&self.cwd).clone();
        let mut shell = lock(&self.shell);
        if let Some(moved) = moves_shell(self.kind, tool, input, cwd.as_deref(), shell.moved) {
            shell.overlap |= !shell.calls.is_empty();
            shell.calls.insert(call.to_owned(), moved);
        }
    }

    fn shell_finished(&self, call: &str, status: &ToolStatus, output: &serde_json::Value) {
        let mut shell = lock(&self.shell);
        if let Some(moved) = shell.calls.remove(call) {
            // A `cd` back counts only if it ran.
            let ran = *status == ToolStatus::Succeeded;
            // The CLI moves a call that takes long to the background, says so,
            // and keeps the folder from before.
            let here = ran && !output.to_string().to_lowercase().contains("background");
            shell.moved = Moved {
                seen: moved.seen || (shell.moved.seen && !ran),
                maybe: moved.maybe || (shell.moved.maybe && (!here || shell.overlap)),
            };
            shell.overlap &= !shell.calls.is_empty();
        }
    }

    /// A turn starts: tool calls run, and count as this turn's.
    fn allow_tool_calls(&self, turn: &str) {
        // Calls that never reported their end may have moved the shell.
        let mut shell = lock(&self.shell);
        let lost = shell.calls.drain().any(|(_, moved)| moved.maybe);
        shell.moved.maybe |= lost;
        shell.overlap = false;
        drop(shell);
        if let Some(tools) = lock(&self.tools).as_ref() {
            tools
                .state
                .send_modify(|state| state.turn = Some(turn.to_owned()));
            tools.connection.registration().allow_calls();
        }
    }

    /// Tool calls from now on run in `mode`.
    fn set_tool_mode(&self, mode: Mode) {
        if let Some(tools) = lock(&self.tools).as_ref() {
            tools.state.send_modify(|state| state.mode = mode);
        }
    }

    /// The turn was stopped: its tool calls and their cards end, and no new
    /// call runs until the next turn.
    fn stop_tool_calls(&self) {
        if let Some(tools) = lock(&self.tools).as_ref() {
            tools.connection.registration().stop_calls();
        }
    }

    /// Ends a server its agent started. False when it doesn't run.
    fn stop_server(&self, id: u64) -> bool {
        lock(&self.tools)
            .as_ref()
            .is_some_and(|tools| tools.connection.registration().stop_server(id))
    }

    /// The agent reports that this call of its failed. One that still waits
    /// for its card has nobody to give its result to any more.
    fn agent_gave_up(&self, call: &str) {
        if let Some(tools) = lock(&self.tools).as_ref() {
            tools.connection.registration().gave_up(call);
        }
    }

    /// Cancels approvals still waiting on the policy, one request's or all,
    /// without a write: from here on none of them can be approved. Returns
    /// the calls whose cards are still to be cancelled.
    fn cancel_approvals(&self, request: Option<&RequestId>) -> Vec<InvocationId> {
        let mut approvals = lock(&self.approvals);
        let calls = match request {
            Some(request) => approvals.calls.remove(request).into_iter().collect(),
            None => {
                approvals.accepting = false;
                std::mem::take(&mut approvals.calls)
                    .into_values()
                    .collect::<Vec<_>>()
            }
        };
        calls
            .into_iter()
            .filter_map(|pending| pending.gate.cancel().then_some(pending.invocation))
            .collect()
    }

    /// Ends the current turn's claim: a starting turn sends nothing.
    fn cancel_turn(&self) -> u64 {
        let stopped = self.turn.fetch_add(1, Ordering::SeqCst) + 1;
        lock(&self.launch_stopped).cancel();
        lock(&self.setup_stopped).cancel();
        stopped
    }
}

/// Folders granted to chat launches during this app run. Removing or
/// changing a project's folder does not revoke a running sandbox's access.
type LaunchFolders = Arc<tokio::sync::RwLock<BTreeSet<PathBuf>>>;

/// Where chats in General work when the user chose no folder for it.
pub fn general_folder(workspace: &Path) -> PathBuf {
    workspace.join("general")
}

/// Every chat this device owns. One per core.
pub struct ChatService {
    store: Store,
    engine: Arc<Engine>,
    launcher: Arc<dyn Launcher>,
    /// Folders for projects without one (General): `<workspace>/<project>`.
    workspace: PathBuf,
    input_ids: Arc<dyn IdSource>,
    runtime: Handle,
    sessions: Mutex<HashMap<ChatId, Arc<Session>>>,
    /// Chats whose queue waits for a Move ([`ChatService::hold_queue`]).
    queue_holds: Mutex<HashSet<ChatId>>,
    /// Queued messages being edited, and when each edit ends unless its
    /// app renews it ([`ChatService::hold_queued`]).
    edit_leases: Mutex<HashMap<(ChatId, uuid::Uuid), Instant>>,
    edit_lease_ms: std::sync::atomic::AtomicU64,
    /// [`reconnect::RECONNECT_AFTER`], or less in tests.
    reconnect_after_ms: AtomicU64,
    network: std::sync::OnceLock<Arc<dyn crate::network::Network>>,
    /// A turn began or waits for the network: the watch looks at it again.
    network_wanted: Arc<tokio::sync::Notify>,
    /// The device was offline at the last look.
    offline: AtomicBool,
    quiet_after_ms: AtomicU64,
    launch_folders: LaunchFolders,
    context: std::sync::OnceLock<Arc<dyn TurnContext>>,
    /// Every git command of this device goes through its locks.
    git: Arc<crate::git::Git>,
    /// The default parent of projects' worktree folders.
    worktree_home: std::sync::OnceLock<PathBuf>,
    /// Where `gh` and `glab` are.
    forge: Arc<Mutex<crate::git::Forge>>,
    /// Due triggers that couldn't fire yet, and when to try them again.
    trigger_waits: Mutex<HashMap<uuid::Uuid, flow::TriggerWait>>,
    /// Restricted chats that wait for a local model, and when to look again.
    local_waits: Mutex<HashMap<ChatId, u64>>,
    /// Chats whose next message waits for the project's code, and what
    /// their transcript says about it.
    code_waits: Mutex<HashMap<ChatId, String>>,
    /// The one question about sensitive text that a chat can have open.
    questions: Mutex<HashMap<ChatId, Arc<tokio::sync::Mutex<()>>>>,
    /// Set once the app quits: open questions end.
    closing: CancellationToken,
    /// Every chat's attachments; by default next to the workspace.
    attachments: std::sync::OnceLock<Attachments>,
    /// One model-list read at a time (#282).
    models_refresh: tokio::sync::Mutex<()>,
    /// What commands were explained as (D30).
    explained: explain::Explained,
}

impl std::fmt::Debug for ChatService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatService")
            .field("workspace", &self.workspace)
            .finish_non_exhaustive()
    }
}

impl ChatService {
    /// `input_ids` numbers the user's messages (tests use the IDs their
    /// recordings expect). Call [`ChatService::recover`] once before use.
    pub fn new(
        store: Store,
        engine: Arc<Engine>,
        launcher: Arc<dyn Launcher>,
        workspace: PathBuf,
        input_ids: Arc<dyn IdSource>,
    ) -> Arc<Self> {
        let git = crate::git::Git::new();
        let forge = Arc::new(Mutex::new(crate::git::Forge::default()));
        let launch_folders = LaunchFolders::default();
        for tool in changes::tools(&store, &git, &forge, &launch_folders) {
            engine.register_tool(tool);
        }
        Arc::new(ChatService {
            store,
            engine,
            launcher,
            workspace,
            input_ids,
            runtime: Handle::current(),
            sessions: Mutex::new(HashMap::new()),
            queue_holds: Mutex::new(HashSet::new()),
            edit_leases: Mutex::new(HashMap::new()),
            edit_lease_ms: std::sync::atomic::AtomicU64::new(flow::EDIT_LEASE.as_millis() as u64),
            quiet_after_ms: AtomicU64::new(pulse::QUIET_AFTER.as_millis() as u64),
            reconnect_after_ms: AtomicU64::new(reconnect::RECONNECT_AFTER.as_millis() as u64),
            network: std::sync::OnceLock::new(),
            network_wanted: Arc::default(),
            offline: AtomicBool::new(false),
            launch_folders,
            context: std::sync::OnceLock::new(),
            git,
            worktree_home: std::sync::OnceLock::new(),
            forge,
            trigger_waits: Mutex::new(HashMap::new()),
            local_waits: Mutex::new(HashMap::new()),
            code_waits: Mutex::new(HashMap::new()),
            questions: Mutex::new(HashMap::new()),
            closing: CancellationToken::new(),
            attachments: std::sync::OnceLock::new(),
            models_refresh: tokio::sync::Mutex::new(()),
            explained: explain::Explained::default(),
        })
    }

    /// Keeps attachments under `root` (the launcher must let each chat's
    /// agent read `<root>/<chat>`). Once, before the first use; later
    /// calls are ignored.
    /// Where attachments are kept, and what no attachment may come from:
    /// the same as the launcher's sandbox denies agents.
    pub fn set_attachments(&self, root: PathBuf, guard: aitvaras_agents::sandbox::Host) {
        let _ = self.attachments.set(Attachments::guarded(root, guard));
    }

    /// Where attachments are kept. Before [`Self::set_attachments`] no file
    /// can be attached (`Attachments::new`).
    pub fn attachments(&self) -> &Attachments {
        self.attachments
            .get_or_init(|| Attachments::new(self.workspace.with_file_name("attachments")))
    }

    /// Stages a copy of a file for the next message, checked against the
    /// limits now, so the user hears which file is too large before Send.
    pub async fn stage_attachment(&self, path: PathBuf) -> Result<AttachmentRef, ChatError> {
        let attachments = self.attachments().clone();
        blocking(move || attachments.stage_file(&path)).await
    }

    /// Stages `data` (a pasted screenshot) as a file named `name`.
    pub async fn stage_attachment_data(
        &self,
        name: String,
        data: Vec<u8>,
    ) -> Result<AttachmentRef, ChatError> {
        let attachments = self.attachments().clone();
        blocking(move || attachments.stage_data(&name, &data)).await
    }

    /// Removes a staged attachment the user took off the message.
    pub async fn discard_attachment(&self, id: uuid::Uuid) -> Result<(), ChatError> {
        let attachments = self.attachments().clone();
        blocking(move || attachments.discard(id)).await
    }

    /// Removes the staged attachments of a draft that is gone. One left
    /// behind is removed at the next start.
    pub async fn discard_attachments(&self, ids: Vec<uuid::Uuid>) {
        for id in ids {
            let _ = self.discard_attachment(id).await;
        }
    }

    /// Removes the drafts of chats and projects that were deleted, also on
    /// another device, with their files.
    pub async fn prune_drafts(&self) -> Result<(), ChatError> {
        if self.read(|store| store.read(drafts::any_gone)).await? {
            let files = self.store.write(drafts::prune).await?;
            self.discard_attachments(files).await;
        }
        Ok(())
    }

    /// Every message not sent yet, with its attachments. One whose file is
    /// gone comes without it.
    pub async fn drafts(&self) -> Result<Vec<Draft>, ChatError> {
        let attachments = self.attachments().clone();
        let stored = self.read(|store| store.read(drafts::list)).await?;
        blocking(move || {
            Ok(stored
                .into_iter()
                .map(|draft| Draft {
                    place: draft.place,
                    text: draft.text,
                    attachments: draft
                        .attachments
                        .into_iter()
                        .filter_map(|id| attachments.restage(id).ok())
                        .collect(),
                    pick: draft.pick,
                })
                .filter(|draft| !draft.text.trim().is_empty() || !draft.attachments.is_empty())
                .collect())
        })
        .await
    }

    /// Keeps a message not sent yet, on this device only. An empty one is
    /// removed.
    pub async fn save_draft(
        &self,
        place: drafts::Place,
        text: String,
        attachments: Vec<uuid::Uuid>,
        pick: Option<String>,
    ) -> Result<(), ChatError> {
        let files = attachments.clone();
        let draft = drafts::Draft {
            place,
            text,
            attachments,
            pick,
        };
        let kept = self
            .store
            .write(move |ctx| drafts::save(ctx, &draft))
            .await?;
        if !kept {
            self.discard_attachments(files).await;
        }
        Ok(())
    }

    /// The folder a chat's agent works in on this device, if it is here:
    /// its worktree, or its project's folder.
    pub async fn folder_of(&self, chat: ChatId) -> Result<Option<PathBuf>, ChatError> {
        let record = self.record(chat).await?;
        Ok(self.chat_folder(record.id, record.project).await.ok())
    }

    /// [`Self::folder_of`] as part of a screen's read. It doesn't look
    /// whether the folder is still there.
    pub fn folder_in(
        &self,
        conn: &rusqlite::Connection,
        chat: ChatId,
        project: ProjectId,
    ) -> Result<Option<PathBuf>, StoreError> {
        let chat = worktrees::place_of(conn, chat)?;
        if let Some(worktree) = aitvaras_store::worktrees::get(conn, chat)? {
            return Ok(Some(worktree.path.into()));
        }
        let folder = chats::folder(conn, project)?.map(PathBuf::from);
        Ok(folder
            .or_else(|| (project == ProjectId::GENERAL).then(|| general_folder(&self.workspace))))
    }

    /// Tells the service about its device. Once; later calls are ignored.
    pub fn set_context(&self, context: Arc<dyn TurnContext>) {
        let _ = self.context.set(context);
    }

    /// Adds a notice row to a chat's transcript. A chat with a live
    /// session gets it through that session, so the session's next rows
    /// go after it instead of over it.
    pub async fn notice(&self, chat: ChatId, text: &str) -> Result<(), ChatError> {
        let session = lock(&self.sessions).get(&chat).cloned();
        if let Some(session) = session {
            let mut state = session.state.lock().await;
            state.transcript.add_marker(Marker::Notice(text.to_owned()));
            return self.flush(&session, &mut state).await;
        }
        let json = serde_json::to_string(&Row::Marker(Marker::Notice(text.to_owned())))
            .map_err(StoreError::from)?;
        self.store
            .write(move |ctx| {
                let Some(record) = chats::get(ctx.conn(), chat)? else {
                    return Ok(());
                };
                chats::write_rows(ctx, chat, &[(record.rows + 1, json)])?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// At startup: turns don't survive a restart. Chats that were running
    /// or waiting become stopped, each with a note in its transcript.
    /// Attachments no draft has, and of chats no longer here, are removed.
    pub async fn recover(&self) -> Result<(), ChatError> {
        let attachments = self.attachments().clone();
        let store = self.store.clone();
        // Best effort: the next start tries again.
        let _ = self.prune_drafts().await;
        tokio::task::spawn_blocking(move || {
            // When in doubt, keep.
            let drafted = store.read(drafts::list).ok().map(|drafts| {
                drafts
                    .into_iter()
                    .flat_map(|draft| draft.attachments)
                    .collect::<HashSet<_>>()
            });
            attachments.sweep(
                |chat| {
                    store
                        .read(|conn| aitvaras_store::mirrors::owns(conn, chat))
                        .unwrap_or(true)
                },
                |id| drafted.as_ref().is_none_or(|drafted| drafted.contains(&id)),
            );
            attachments.sweep_outbox(|id| {
                store
                    .read(|conn| turns::outbox_contains(conn, id))
                    .unwrap_or(true)
            });
        })
        .await
        .map_err(|_| ChatError::Invalid("the attachment cleanup was cancelled".into()))?;
        for chat in self.launcher.kept_chats().await {
            // Only what this database knows was deleted: another state
            // folder's chats keep theirs in the same place.
            let deleted = self
                .read(move |store| {
                    store.read(|conn| {
                        use aitvaras_store::mirrors::{is_deleted, owns};
                        Ok(is_deleted(conn, chat)? && !owns(conn, chat)?)
                    })
                })
                .await;
            if matches!(deleted, Ok(true)) {
                self.launcher.forget_chat(chat).await;
            }
        }
        let marker = serde_json::to_string(&Row::Marker(Marker::Notice(
            "Stopped: Aitvaras quit during this turn.".into(),
        )))
        .map_err(StoreError::from)?;
        let device = self.store.device_hex();
        self.store
            .write(move |ctx| {
                ctx.ensure_general()?;
                crate::grants::turn_off_useless(ctx)?;
                // A Move this device was offering can't finish after a
                // restart: the chat stays here, unfrozen.
                moves::abort_offered(ctx)?;
                // Nor does an edit of a queued message (#463): its app is
                // gone or opens the editor again.
                turns::release_all_held(ctx)?;
                // Nor does a chat that waited for the network go on.
                aitvaras_store::subchats::send_all_held(ctx)?;
                for chat in chats::stop_all_active(ctx)? {
                    let record =
                        chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
                    turns::leave_turn(ctx, chat)?;
                    let mut by_user = false;
                    // Without the turn's record the app quit in order, and
                    // stored whose turn it was.
                    let mut goes_on = true;
                    let mut opening = false;
                    if let Some(json) = chats::edit_audit(ctx.conn(), chat)? {
                        let audit: EditAudit = serde_json::from_str(&json)?;
                        let rows = chats::range(ctx.conn(), chat, audit.first_seq, record.rows)?
                            .into_iter()
                            .map(|row| serde_json::from_str(&row.json))
                            .collect::<Result<Vec<Row>, _>>()?;
                        by_user = subchats::opened_by_user(&rows);
                        goes_on = audit.goes_on;
                        opening = audit.first_seq == 1;
                        // The agent the turn ran on, also with a switch pending.
                        let kind = parse_agent(record.running_agent())
                            .map_err(|error| StoreError::Corrupt(error.to_string()))?;
                        edit_audit::finish(
                            ctx,
                            chat,
                            audit.entries(&rows, chat, record.project, kind, device.clone()),
                        )?;
                    }
                    chats::write_rows(ctx, chat, &[(record.rows + 1, marker.clone())])?;
                    let report = subchats::TurnReport {
                        outcome: aitvaras_model::conversation::Outcome::Failed,
                        text: "Aitvaras was restarted while its turn ran.".into(),
                        answer: None,
                        by_user,
                        opening,
                        goes_on,
                        held: false,
                    };
                    subchats::store_turn_end(ctx, chat, ChatStatus::Stopped, Some(&report))?;
                }
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Starts a chat in a project with its first message (the first Send
    /// creates the chat, so abandoned drafts leave nothing behind).
    pub async fn start_chat(
        self: &Arc<Self>,
        project: ProjectId,
        backend: impl Into<Backend> + Send,
        text: &str,
    ) -> Result<ChatId, ChatError> {
        self.start_chat_in_mode(project, backend, text, None).await
    }

    /// Starts the first turn in the selected mode and remembers the choice.
    pub async fn start_chat_in_mode(
        self: &Arc<Self>,
        project: ProjectId,
        backend: impl Into<Backend> + Send,
        text: &str,
        mode: Option<Mode>,
    ) -> Result<ChatId, ChatError> {
        self.start_chat_with(
            project,
            backend,
            text,
            StartOptions {
                mode,
                ..StartOptions::default()
            },
        )
        .await
    }

    /// Starts a chat, in a worktree of its own when `options` say so.
    pub async fn start_chat_with(
        self: &Arc<Self>,
        project: ProjectId,
        backend: impl Into<Backend> + Send,
        text: &str,
        mut options: StartOptions,
    ) -> Result<ChatId, ChatError> {
        let backend = backend.into();
        let text = validate_message(text, !options.attachments.is_empty())?;
        self.check_runs_here(project).await?;
        let id = options
            .id
            .unwrap_or_else(|| ChatId::new(self.store.ids().as_ref()));
        // Before the chat exists: an attachment that can't go (discarded,
        // or an image that only now turns out unreadable) leaves no empty
        // chat or worktree behind.
        let attachments = if options.attachments.is_empty() {
            Vec::new()
        } else {
            let store = self.attachments().clone();
            let ids = std::mem::take(&mut options.attachments);
            blocking(move || store.commit(id, &ids, NATIVE)).await?
        };
        let result = self
            .create_and_send(id, project, backend, text, &options, (&attachments, None))
            .await;
        if result.is_err() && !attachments.is_empty() {
            let store = self.attachments().clone();
            let _ = tokio::task::spawn_blocking(move || store.restore(id, &attachments)).await;
        }
        result.map(|()| id)
    }

    /// Starts a subchat the user approved on its card. Only that path
    /// supplies an identity. Never inherit the last model, effort or
    /// permissions from the project.
    pub async fn start_worker(
        self: &Arc<Self>,
        id: ChatId,
        under: Under,
        project: ProjectId,
        backend: impl Into<Backend> + Send,
        brief: &str,
        options: StartOptions,
    ) -> Result<(), ChatError> {
        self.check_runs_here(project).await?;
        let text = validate_message(brief, false)?;
        self.create_and_send(
            id,
            project,
            backend.into(),
            text,
            &options,
            (&[], Some(under)),
        )
        .await
    }

    async fn create_and_send(
        self: &Arc<Self>,
        id: ChatId,
        project: ProjectId,
        backend: Backend,
        text: String,
        options: &StartOptions,
        input: (&[AttachmentRef], Option<Under>),
    ) -> Result<(), ChatError> {
        let (attachments, creator) = input;
        let mode = options.mode;
        self.check_account(&backend).await?;
        let (model, effort) = self.new_chat_model(project, &backend, options).await?;
        self.check_start(&backend, &model, options.mark).await?;
        if let Some(parent) = options.parent {
            // Before anything is stored, so a refused start leaves no chat.
            let mark = self.record(parent).await?.mark.for_subchat();
            self.check_start(&backend, &model, mark).await?;
        }
        if creator.is_some()
            && (mode.is_none()
                || model.is_empty()
                || options.model.as_ref() != Some(&model)
                || options.effort.as_ref() != Some(&effort))
        {
            return Err(ChatError::Invalid(
                "The choices for this subchat changed. Review its start again.".into(),
            ));
        }
        let coming = match self.code_here(project).await {
            CodeHere::Yes => false,
            CodeHere::Coming(_) => true,
            CodeHere::Missing(why) => return Err(ChatError::Invalid(why)),
        };
        let worktree = if options.worktree && !coming {
            Some(self.create_worktree(id, project).await?.0)
        } else {
            None
        };
        let later = options.worktree && coming;
        let title = if let Some(title) = &options.review {
            title.clone()
        } else if creator.is_some() || has_title_text(&text) {
            placeholder_title(&text)
        } else if text.is_empty() {
            "Attachment".to_owned()
        } else {
            "New chat".to_owned()
        };
        let text = match &creator {
            Some(under) => aitvaras_model::handed::task(under.parent, under.edited, &text),
            None => text,
        };
        // A subchat runs on the one model its start named. A review is
        // Aitvaras's too: it is no choice for the project's next chats.
        let by_user = creator.is_none() && options.review.is_none();
        let reviews = options.review.is_some();
        let kind = match by_user {
            true => self.kind_of(&backend, &model).await,
            false => String::new(),
        };
        let mut chat = NewChat::by_user(id, project, backend.name(), title);
        chat.user_started = by_user;
        chat.mode = mode;
        chat.model = model;
        chat.effort = effort;
        let registered = worktree.clone();
        let mark = match creator.is_some() {
            true => options.mark.for_subchat(),
            false => options.mark,
        };
        let brief = creator.map(|under| (under, text.clone()));
        let under = options.parent;
        let created = self
            .store
            .write(move |ctx| {
                if !ops::project_is_live(ctx.conn(), project)? {
                    return Err(StoreError::NotFound("project"));
                }
                chats::create(ctx, &chat)?;
                chats::follow(ctx, id, &kind, true)?;
                aitvaras_store::restricted::inherit(ctx, id, mark)?;
                if !reviews {
                    chats::request_initial_title(ctx, id)?;
                }
                let queued = if let Some((Under { parent, at, .. }, brief)) = brief {
                    let (device, state) = at.as_ref().map_or((None, None), |(device, state)| {
                        (Some(device.as_str()), Some(state))
                    });
                    Some(aitvaras_store::workers::record_start(
                        ctx, parent, id, &brief, device, state,
                    )?)
                } else if let Some(parent) = under {
                    // Sending the first message was the user's word, so no
                    // card. It starts below Full access, as any subchat.
                    let owner = chats::get(ctx.conn(), parent)?
                        .filter(|owner| {
                            owner.project == project
                                && !owner.archived
                                && owner.status != ChatStatus::Moving
                        })
                        .ok_or(StoreError::NotFound("chat"))?
                        .at(ctx.now_ms());
                    let most = lower(owner.mode, Mode::Auto);
                    let mode = lower(mode.unwrap_or(owner.mode), most);
                    aitvaras_store::restricted::inherit(ctx, id, owner.mark.for_subchat())?;
                    aitvaras_store::subchats::attach(ctx, id, parent, None, None)?;
                    chats::set_own_mode(ctx, id, mode)?;
                    if reviews {
                        aitvaras_store::reviews::start(ctx, parent, id)?;
                    }
                    None
                } else {
                    if let Some(mode) = mode {
                        chats::set_mode(ctx, id, mode)?;
                    }
                    None
                };
                if let Some(worktree) = &registered {
                    aitvaras_store::worktrees::insert(ctx, worktree)?;
                }
                if later {
                    aitvaras_store::project_code::want_worktree(ctx, id, true)?;
                }
                Ok(queued)
            })
            .await;
        let dequeue = match created {
            Ok(id) => id,
            Err(error) => {
                if let Some(worktree) = &worktree {
                    self.drop_worktree(worktree).await;
                }
                return Err(error.into());
            }
        };
        let start = TurnStart {
            from_user: true,
            dequeue,
            next_only: dequeue.is_some(),
            attachments: Attaching::Committed(attachments.to_vec()),
            ..TurnStart::default()
        };
        self.start_turn(id, text, Opening::User, start, dequeue.is_none())
            .await
            .map(|_| ())
    }

    /// A project whose files live on one device runs chats only there
    /// (D22).
    async fn check_runs_here(&self, project: ProjectId) -> Result<(), ChatError> {
        let settings = self
            .read(move |store| {
                store.read(|conn| {
                    if !ops::project_is_live(conn, project)? {
                        return Ok(None);
                    }
                    ops::project_settings(conn, project).map(Some)
                })
            })
            .await?
            .ok_or(ChatError::NotFound("project"))?;
        if let aitvaras_model::StorageMode::OneDevice { device } = settings.storage {
            let here = self.context.get().and_then(|c| c.device());
            if here.as_deref() != Some(device.as_str()) {
                return Err(ChatError::Invalid(
                    "This project's files live on another device, so its chats run there. \
                     Change the project's Files setting to continue here."
                        .into(),
                ));
            }
        }
        Ok(())
    }

    /// Sends a message. While a turn runs (or earlier messages still wait)
    /// it joins the queue instead and goes out in order (chat.md, "Queue").
    /// "/compact" during a turn waits for the next turn boundary instead.
    pub async fn send(self: &Arc<Self>, chat: ChatId, text: &str) -> Result<Sent, ChatError> {
        self.send_with(chat, text, Vec::new(), SendTiming::IntoTurn)
            .await
    }

    /// Sends a message with staged attachments
    /// ([`ChatService::stage_attachment`]); either may be empty, not both.
    /// Attachments move into the chat when the message joins its queue
    /// or starts a turn. A running turn takes the message without stopping,
    /// if its agent can; `timing` can choose otherwise.
    pub async fn send_with(
        self: &Arc<Self>,
        chat: ChatId,
        text: &str,
        attachments: Vec<uuid::Uuid>,
        timing: SendTiming,
    ) -> Result<Sent, ChatError> {
        let text = validate_message(text, !attachments.is_empty())?;
        self.check_model(chat).await?;
        let start = TurnStart {
            from_user: true,
            attachments: Attaching::Staged(attachments),
            into_turn: timing == SendTiming::IntoTurn,
            ..TurnStart::default()
        };
        let sent = self
            .start_turn(chat, text, Opening::User, start, true)
            .await?;
        self.stop_for(chat, sent, timing);
        Ok(sent)
    }

    /// Starts a turn with a note from Aitvaras itself instead of a user
    /// message, such as the request to prepare a Move (D11). The transcript
    /// shows the note as a system row; the turn runs like any other, in the
    /// chat's mode and under the same policy. Refused while a turn runs.
    pub async fn send_note(self: &Arc<Self>, chat: ChatId, note: &str) -> Result<(), ChatError> {
        self.note_unless(chat, note, None).await
    }

    /// `unless_stopped`: see [`TurnStart::unless_stopped`].
    async fn note_unless(
        self: &Arc<Self>,
        chat: ChatId,
        note: &str,
        unless_stopped: Option<i64>,
    ) -> Result<(), ChatError> {
        let note = validate(note)?;
        let start = TurnStart {
            unless_stopped,
            ..TurnStart::default()
        };
        self.start_turn(chat, note, Opening::Note, start, false)
            .await
            .map(|_| ())
    }

    /// Fails when the project was deleted: its chats take no messages.
    async fn check_project(&self, project: ProjectId) -> Result<(), ChatError> {
        let live = self
            .read(move |store| store.read(|conn| ops::project_is_live(conn, project)))
            .await?;
        live.then_some(()).ok_or(ChatError::NotFound("project"))
    }

    /// Starts a turn. `start` is stored in the same write as the turn's
    /// first row and running status, so both happen or neither does. With
    /// `queue_if_busy`, a message for a busy chat joins its queue instead.
    async fn start_turn(
        self: &Arc<Self>,
        chat: ChatId,
        text: String,
        opening: Opening,
        mut start: TurnStart,
        queue_if_busy: bool,
    ) -> Result<Sent, ChatError> {
        // A switch can replace the session while this waits: then again,
        // on the one that replaced it.
        let (mut session, sending) = loop {
            let record = self.record(chat).await?;
            let kind = parse_agent(record.running_agent())?;
            let session = self.session(&record, kind);
            let sending = Arc::clone(&session.sending).lock_owned().await;
            if self.is_current(&session) {
                break (session, sending);
            }
        };
        let record = self.record(chat).await?;
        if record.archived {
            // Unarchiving wouldn't help a chat whose project is gone.
            self.check_project(record.project).await?;
            return Err(ChatError::Invalid(
                "Unarchive this chat before sending.".into(),
            ));
        }
        if record.status == ChatStatus::Moving {
            return Err(ChatError::Moving);
        }
        if !record.status.is_active() {
            self.check_next_model(&record).await?;
        }
        if record.status.is_active()
            && matches!(opening, Opening::User)
            && text == COMPACT_COMMAND
            && start.delivery.is_none()
            && !start.attachments.is_some()
        {
            self.check_project(record.project).await?;
            let mut live = lock(&session.live);
            if !live.compacting && !live.compact_queued {
                live.compact_queued = true;
                self.store.announce(Change::Chat(chat));
            }
            return Ok(Sent::Started);
        }
        let code = if record.status.is_active() {
            CodeHere::Yes
        } else {
            self.chat_code_here(chat, record.project).await?
        };
        // Only a chat at rest sends its queue by itself.
        let waits = matches!(code, CodeHere::Coming(_)) && record.status == ChatStatus::Idle;
        if queue_if_busy {
            let (waiting, paused) = self
                .read(move |store| {
                    store.read(|conn| {
                        Ok((turns::queue(conn, chat)?, turns::queue_paused(conn, chat)?))
                    })
                })
                .await?;
            // Behind messages still waiting in a chat that isn't paused, so
            // the order holds.
            let behind = record.status == ChatStatus::Idle && !paused && !waiting.is_empty();
            // A Stop can precede outbox replay or arrive during a live transfer.
            if record.status.is_active()
                || behind
                || waits
                || (record.automation_paused && !start.may_resume(&record))
            {
                let (attachments, committed_here) =
                    self.commit_attachments(chat, &mut start).await?;
                let queued_text = text.clone();
                let delivery = start.delivery;

                let into_turn = start.into_turn && self.takes(&record, &text);
                let queued_attachments = attachments.clone();
                let project = record.project;
                let queued = self
                    .store
                    .write(move |ctx| {
                        if !ops::project_is_live(ctx.conn(), project)? {
                            return Err(StoreError::NotFound("project"));
                        }
                        if let Some(id) = delivery
                            && !turns::mark_delivered(ctx, chat, id)?
                        {
                            return Err(StoreError::Refused(flow::ALREADY_DELIVERED));
                        }
                        let resumes = match chats::get(ctx.conn(), chat)? {
                            Some(r) if r.automation_paused || waits => start.may_resume(&r),
                            // Paused by a failure alone, as the agent's own
                            // turn in a failed chat leaves it: any message of
                            // the user's resumes it, as in a chat at rest.
                            Some(_) => start.from_user && turns::queue_paused(ctx.conn(), chat)?,
                            None => false,
                        };
                        if resumes {
                            turns::pause_automation(ctx, chat, false)?;
                        }
                        turns::enqueue_as(ctx, chat, &queued_text, &queued_attachments, into_turn)
                    })
                    .await;
                if queued.is_err() && committed_here {
                    self.restore_attachments(chat, attachments).await;
                }
                let id = queued?;
                // Always: the turn may have ended between the status read
                // above and this write, after its own kick found the queue
                // empty. The kick only sends while the chat is idle, and a
                // turn's end writes idle before kicking, so one of the two
                // kicks sees this message.
                self.kick_queue(chat);
                return Ok(Sent::Queued(id));
            }
        }
        if record.status.is_active() {
            return Err(ChatError::Busy);
        }
        let ready = match code {
            CodeHere::Yes => self
                .settle_worktree(chat, record.project)
                .await
                .map_err(|error| error.to_string()),
            CodeHere::Coming(why) if start.dequeue.is_some() => Err(format!(
                "{why} The message goes out by itself once it's here."
            )),
            CodeHere::Coming(why) => Err(format!("{why} Send it again once it's here.")),
            CodeHere::Missing(why) => Err(why),
        };
        if let Err(why) = ready {
            // A message in the queue stays there.
            return match start.dequeue {
                Some(id) => {
                    self.wait_for_code(chat, &why).await;
                    Ok(Sent::Queued(id))
                }
                None => Err(ChatError::Invalid(why)),
            };
        }
        let (attachments, committed_here) = self.commit_attachments(chat, &mut start).await?;
        start.attachments = Attaching::Committed(attachments.clone());
        let mut record = record;
        let mut _next_sending = None;
        match self
            .switch_gate(&record, &text, opening, &start, &attachments, &session)
            .await
        {
            Ok(switch::Gate::Stay) => {}
            Ok(switch::Gate::Switched(next, sending)) => {
                // Held until the turn runs, like the old session's.
                _next_sending = Some(sending);
                session = next;
                record = self.record(chat).await?;
            }
            Ok(switch::Gate::Held(id)) => return Ok(Sent::Queued(id)),
            Ok(switch::Gate::Retry) => {
                drop(sending);
                return Box::pin(self.start_turn(chat, text, opening, start, queue_if_busy)).await;
            }
            Err(error) => {
                if committed_here {
                    self.restore_attachments(chat, attachments).await;
                }
                return Err(error);
            }
        }
        let result = self
            .start_idle_turn(session, record, text, opening, start, false)
            .await;
        if result.is_err() && committed_here {
            self.restore_attachments(chat, attachments).await;
        }
        result.map(|()| Sent::Started)
    }

    async fn commit_attachments(
        &self,
        chat: ChatId,
        start: &mut TurnStart,
    ) -> Result<(Vec<aitvaras_agents::AttachmentRef>, bool), ChatError> {
        Ok(match std::mem::take(&mut start.attachments) {
            Attaching::Staged(ids) if ids.is_empty() => (Vec::new(), false),
            Attaching::Staged(ids) => {
                let store = self.attachments().clone();
                (
                    blocking(move || store.commit(chat, &ids, NATIVE)).await?,
                    true,
                )
            }
            Attaching::Committed(refs) => (refs, false),
        })
    }

    async fn restore_attachments(
        &self,
        chat: ChatId,
        attachments: Vec<aitvaras_agents::AttachmentRef>,
    ) {
        let store = self.attachments().clone();
        let _ = blocking(move || {
            store.restore(chat, &attachments);
            Ok(())
        })
        .await;
    }

    async fn start_idle_turn(
        self: &Arc<Self>,
        session: Arc<Session>,
        record: ChatRecord,
        text: String,
        opening: Opening,
        mut start: TurnStart,
        from_queue: bool,
    ) -> Result<(), ChatError> {
        // No turn starts in Full access after its time is up, nor on an
        // agent outside the sandbox once Full access is off.
        let record = self.end_ended_full_access(&session, record).await?;
        self.settle_sandbox(&session, &record).await;
        self.follow_mode(&session, &record);
        // Moved into the chat's folder by now (`start_turn`).
        let attachments = match &start.attachments {
            Attaching::Committed(refs) => refs.clone(),
            Attaching::Staged(_) => Vec::new(),
        };
        // A turn the agent starts in a stopped or failed chat keeps its queue
        // paused; the user's own turns resume it.
        start.retryable = start.mail.is_none()
            && opening != Opening::Note
            && (text != COMPACT_COMMAND || !attachments.is_empty());
        start.queue_paused = match opening {
            Opening::Autonomous(_) => {
                matches!(record.status, ChatStatus::Stopped | ChatStatus::Failed).then_some(true)
            }
            _ if start.attempt.is_some()
                || start.from_user
                || start.dequeue.is_some()
                || start.delivery.is_some() =>
            {
                Some(false)
            }
            _ => None,
        };
        // The project may have become one device's after this chat began
        // here: its files are there now, so the agent doesn't run here.
        let mut can_run = self.check_runs_here(record.project).await;
        // A worktree deleted by hand: the agent would work nowhere.
        if can_run.is_ok() && self.worktree(record.id).await?.is_some() {
            can_run = self
                .chat_folder(record.id, record.project)
                .await
                .map(|_| ())
                .map_err(ChatError::GitState);
        }
        if can_run.is_ok() {
            self.note_repository(&session, record.id, record.project)
                .await;
        }
        // The agent has a carried message already, under this ID. One that
        // ended just now took it along, and a new process passes over an ID
        // its session has seen.
        let input = start
            .carried
            .filter(|_| session.agent().is_some())
            .unwrap_or_else(|| InputId(self.input_ids.new_uuid()));
        let turn = {
            let mut state = session.state.lock().await;
            let compacting = matches!(opening, Opening::User)
                && text == COMPACT_COMMAND
                && attachments.is_empty();
            let turn = {
                let mut live = lock(&session.live);
                // Stop sees either the queued request or its turn number,
                // even before the store publishes the running status.
                if from_queue && !std::mem::take(&mut live.compact_queued) {
                    return Ok(());
                }
                can_run?;
                live.compacting = compacting;
                session.turn.fetch_add(1, Ordering::SeqCst) + 1
            };
            // A command alone goes out without the catch-up (chat.md).
            let caught_up = if opening != Opening::Note && !text.starts_with('/') {
                lock(&session.caught_up).take()
            } else {
                None
            };
            if let Some(caught_up) = &caught_up {
                state.transcript.add_marker(caught_up.clone());
            }
            let marker = match opening {
                Opening::User => {
                    state
                        .transcript
                        .user_sent_with(input, text.clone(), attachments.clone());
                    None
                }
                Opening::Note => Some(Marker::Notice(text.clone())),
                Opening::Autonomous(reason) => Some(Marker::Autonomous(reason)),
            };
            if let Some(marker) = &marker {
                state.transcript.add_marker(marker.clone());
            }
            let trigger = match opening {
                Opening::Autonomous(WakeReason::Scheduled) => Trigger::Schedule,
                _ => Trigger::Agent,
            };
            let begun = self
                .begin_edits(
                    &session,
                    &mut state,
                    record.mode,
                    Some(input),
                    trigger,
                    Some((&start, &text)),
                )
                .await;
            if let Err(error) = begun {
                // Both the row and the running status are rolled back.
                lock(&session.live).compacting = false;
                let index = state.transcript.rows().len().saturating_sub(1);
                let withdrawn = match &marker {
                    Some(marker) => state.transcript.withdraw_marker(marker),
                    None => state.transcript.withdraw(input),
                };
                if withdrawn {
                    state.unsaved.remove(&index);
                }
                if let Some(caught_up) = caught_up {
                    let index = state.transcript.rows().len().saturating_sub(1);
                    if state.transcript.withdraw_marker(&caught_up) {
                        state.unsaved.remove(&index);
                    }
                    *lock(&session.caught_up) = Some(caught_up);
                }
                return Err(error);
            }
            turn
        };
        if start.carried == Some(input) && session.agent().is_some() {
            return Ok(());
        }
        let mut turn_input = TurnInput::text(input, text);
        if opening == Opening::User
            && start.from_user
            && ((record.title_pending && !session.title_offered.load(Ordering::SeqCst))
                || turn_input.text.starts_with("/rename "))
        {
            let rename = turn_input
                .text
                .strip_prefix("/rename ")
                .filter(|name| !name.trim().is_empty());
            if has_title_text(&turn_input.text) || rename.is_some() {
                let placeholder = placeholder_title(rename.unwrap_or(&turn_input.text));
                let requested = rename.is_some();
                let chat = record.id;
                let title_rev = record.title_rev;
                let offered = self
                    .store
                    .write(move |ctx| {
                        chats::offer_title(
                            ctx,
                            chat,
                            &input.0.to_string(),
                            &placeholder,
                            requested,
                            title_rev,
                        )
                    })
                    .await
                    .unwrap_or(false);
                if offered {
                    session.title_offered.store(true, Ordering::SeqCst);
                    if let Some(name) = rename {
                        turn_input.text = format!("Rename this chat: {name}");
                    }
                    let project = record.project;
                    let wanted = self
                        .read(move |store| {
                            store.read(|conn| aitvaras_tools::glyphs::wanted(conn, project))
                        })
                        .await
                        .unwrap_or_default();
                    turn_input.facts = Some(aitvaras_tools::title::instructions(wanted.as_deref()));
                }
            }
        }
        turn_input.attachments = self.attachments().for_agent(record.id, &attachments);
        self.spawn_turn(session, record, turn_input, turn);
        Ok(())
    }

    fn spawn_turn(
        self: &Arc<Self>,
        session: Arc<Session>,
        record: ChatRecord,
        turn_input: TurnInput,
        turn: u64,
    ) {
        let service = Arc::clone(self);
        *lock(&session.unsent) = Some(turn_input.id);
        self.runtime.spawn(async move {
            let run = Arc::clone(&service).run_turn(session.clone(), record, turn_input, turn);
            if caught(run).await.is_err() {
                service
                    .turn_broke(&session, || session.is_current(turn))
                    .await;
            }
        });
    }

    /// Something in Aitvaras itself failed during a turn (#576). Nobody
    /// knows what its agent waits for now, so the agent ends, and the turn
    /// with it, like one whose process crashed: with Retry and Continue.
    /// Cards still open are cancelled, never approved.
    ///
    /// The session goes too, since what it held may be half changed. The
    /// next message starts from the rows that were stored. Both locks are
    /// held to the end, so no message starts an agent on it meanwhile, which
    /// nothing could stop later. `still` says, once they are, whether what
    /// broke still runs: a Stop or a next turn may have come first.
    async fn turn_broke(self: &Arc<Self>, session: &Arc<Session>, still: impl Fn() -> bool) {
        let _sending = session.sending.lock().await;
        let _launching = session.launching.lock().await;
        if !self.is_current(session) || !still() {
            return;
        }
        session.cancel_turn();
        let chat = session.chat;
        let ended = caught(async {
            self.detach(session).await;
            let runs = self.record(chat).await.map(|chat| chat.status.is_active());
            if runs.unwrap_or(true) {
                self.end_turn(
                    session,
                    Some(Marker::Stopped(TurnOutcome::Failed(FailureKind::Crashed))),
                    ChatStatus::Failed,
                )
                .await;
            }
        })
        .await;
        if ended.is_err() {
            // What the session holds is what's broken: only the status.
            self.stop_approvals(session, None).await;
            let _ = self.set_status(chat, ChatStatus::Failed, None).await;
        }
        // Not while a message is stored through it (`store_message`).
        let _state = session.state.lock().await;
        let mut sessions = lock(&self.sessions);
        if sessions
            .get(&chat)
            .is_some_and(|current| Arc::ptr_eq(current, session))
        {
            sessions.remove(&chat);
        }
    }

    /// Resume pending work without manufacturing a user message.
    async fn resume_automation(self: &Arc<Self>, chat: ChatId) -> Result<(), ChatError> {
        let (_session, _sending) = self.locked_session(chat).await?;
        self.store
            .write(move |ctx| {
                let record = chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
                if !record.automation_paused {
                    return Ok(());
                }
                if record.archived || record.status.is_active() {
                    return Err(StoreError::Refused("Chat unavailable"));
                }
                turns::pause_automation(ctx, chat, false)?;
                let seq = aitvaras_store::conversation::last_turn_row(ctx.conn(), chat)?;
                let limited = record.status == ChatStatus::Stopped
                    && chats::range(ctx.conn(), chat, seq, seq)?
                        .first()
                        .is_some_and(|row| {
                            matches!(
                                serde_json::from_str::<Row>(&row.json),
                                Ok(Row::Marker(Marker::Stopped(TurnOutcome::UsageLimit { .. })))
                            )
                        });
                // Keep the failure notice and Retry available when Resume
                // has no work to release.
                let retry_only = record.status == ChatStatus::Failed
                    && turns::queue(ctx.conn(), chat)?.is_empty()
                    && !aitvaras_store::conversation::pending(ctx.conn(), Some(chat))?
                        .iter()
                        .any(|(_, m)| aitvaras_store::conversation::wakes(chat, m));
                if !limited
                    && !retry_only
                    && matches!(record.status, ChatStatus::Stopped | ChatStatus::Failed)
                {
                    switch::settle(ctx, chat, record.status)?;
                    chats::set_status(ctx, chat, ChatStatus::Idle, None)?;
                }
                Ok(())
            })
            .await?;
        self.kick_queue(chat);
        Ok(())
    }

    /// Pause future automation even when there is no turn to interrupt.
    /// `ours`: to go on after an outage, not by the user.
    async fn pause_automation(self: &Arc<Self>, chat: ChatId, ours: bool) -> Result<(), ChatError> {
        let record = self.record(chat).await?;
        let session = self.session(&record, parse_agent(&record.agent)?);
        // Before any write, which can take a while: an approval that comes
        // after Stop doesn't count.
        lock(&session.pulse).outage.stopped = true;
        self.release_held(&session);
        let cancelled = if record.status.is_active() {
            session.stop_tool_calls();
            session.cancel_approvals(None)
        } else {
            Vec::new()
        };
        let paused = self
            .store
            .write(move |ctx| {
                turns::pause_automation(ctx, chat, true)?;
                // One that waited for the network stays stopped. For ours
                // `settle_held` decides, once it went on or didn't.
                if !ours {
                    aitvaras_store::subchats::send_held(ctx, chat, true)?;
                }
                // Nobody here answers its subchats until it goes on.
                aitvaras_store::subchats::pass_on_open(ctx, chat, true)
            })
            .await;
        self.end_cancelled(cancelled).await;
        // Its waiting calls are gone, so the turn is stopped also when the
        // pause couldn't be stored.
        self.stop_turn(chat, &session).await?;
        Ok(paused?)
    }

    /// Stops the chat's turn, if one runs.
    async fn stop_turn(
        self: &Arc<Self>,
        chat: ChatId,
        session: &Arc<Session>,
    ) -> Result<(), ChatError> {
        // At the turn boundary the handoff holds the sending lock while the
        // chat is idle. Cancel the queued command even during that handoff.
        if self.stop_compaction(session) && !self.record(chat).await?.status.is_active() {
            return Ok(());
        }
        let (session, stopping) = {
            // The session may have been replaced while this waited; what
            // runs now is what stops.
            let (session, _sending) = self.locked_session(chat).await?;
            self.stop_compaction(&session);
            if !self.record(chat).await?.status.is_active() {
                return Ok(());
            }
            let stopped = session.cancel_turn();
            // What came since, or in a turn that was only starting.
            session.stop_tool_calls();
            self.stop_approvals(&session, None).await;
            let _ = self
                .store
                .write(move |ctx| chats::revoke_title(ctx, chat))
                .await;
            let stopping = session.stopped(stopped).await;
            (session, stopping)
        };
        // Let completion events proceed while the CLI acknowledges Stop.
        if !session.is_current(stopping.number) {
            return Ok(());
        }
        self.interrupt(&session, stopping).await
    }

    fn stop_compaction(&self, session: &Session) -> bool {
        let cancelled = {
            let mut live = lock(&session.live);
            if live.compacting {
                session.cancel_turn();
            }
            std::mem::take(&mut live.compact_queued)
        };
        if cancelled {
            self.store.announce(Change::Chat(session.chat));
        }
        cancelled
    }

    /// Approves or rejects a plan the agent proposed.
    pub async fn answer_plan(
        &self,
        chat: ChatId,
        request: &str,
        approve: bool,
        feedback: Option<String>,
    ) -> Result<(), ChatError> {
        self.answer_plan_on(chat, request, approve, feedback, None)
            .await
    }

    /// [`ChatService::answer_plan`], answered on the other device with
    /// this name.
    pub async fn answer_plan_on(
        &self,
        chat: ChatId,
        request: &str,
        approve: bool,
        feedback: Option<String>,
        on: Option<String>,
    ) -> Result<(), ChatError> {
        let answer = if approve {
            Answer::ApprovePlan
        } else {
            Answer::RejectPlan {
                feedback: feedback.unwrap_or_default(),
            }
        };
        self.answer(chat, request, answer, on).await
    }

    /// Answers the agent's questions, keyed by question ID.
    pub async fn answer_questions(
        &self,
        chat: ChatId,
        request: &str,
        answers: BTreeMap<String, Vec<String>>,
    ) -> Result<(), ChatError> {
        self.answer_questions_on(chat, request, answers, None).await
    }

    /// [`ChatService::answer_questions`], answered on the other device with
    /// this name.
    pub async fn answer_questions_on(
        &self,
        chat: ChatId,
        request: &str,
        answers: BTreeMap<String, Vec<String>>,
        on: Option<String>,
    ) -> Result<(), ChatError> {
        self.answer(chat, request, Answer::Answers(answers), on)
            .await
    }

    async fn answer(
        &self,
        chat: ChatId,
        request: &str,
        answer: Answer,
        on: Option<String>,
    ) -> Result<(), ChatError> {
        let session = lock(&self.sessions)
            .get(&chat)
            .cloned()
            .ok_or(ChatError::NotFound("request"))?;
        if !session.live().open_requests.iter().any(|r| r.id == request) {
            return Err(ChatError::NotFound("request"));
        }
        let agent = session.agent().ok_or(ChatError::NotFound("request"))?;
        let how = match &answer {
            Answer::Allow { .. } | Answer::ApprovePlan => Decided::Allowed,
            Answer::Deny { .. } | Answer::RejectPlan { .. } => Decided::Denied,
            Answer::Answers(_) => Decided::Answered,
        };
        // Before: the agent may settle the request at once.
        let noted = Self::note_decision(&session, request, CardDecision { how, on });
        let given = agent.answer(&RequestId(request.to_owned()), answer).await;
        if noted && given.is_err() {
            Self::forget_decision(&session, request);
        }
        given.map_err(|error| ChatError::Invalid(error.to_string()))
    }

    /// The user looked at the chat: it's no longer "finished, unseen".
    pub async fn mark_seen(&self, chat: ChatId) -> Result<(), ChatError> {
        self.store
            .write(move |ctx| chats::mark_seen(ctx, chat))
            .await?;
        Ok(())
    }

    pub async fn rename(self: &Arc<Self>, chat: ChatId, title: &str) -> Result<(), ChatError> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > 120 || title.chars().any(char::is_control) {
            return Err(ChatError::Invalid(
                "Enter a title of 1–120 characters on one line.".into(),
            ));
        }
        self.edit_label(chat, LabelEdit::Rename(title.to_owned()))
            .await
    }

    /// Sets the chat's glyph to one of the design set.
    pub async fn set_glyph(self: &Arc<Self>, chat: ChatId, glyph: &str) -> Result<(), ChatError> {
        use aitvaras_tools::glyphs;
        if glyphs::known(glyph).is_none() || glyph == glyphs::FOLDER {
            return Err(ChatError::Invalid("No chat can have that icon.".into()));
        }
        self.edit_label(chat, LabelEdit::Glyph(glyph.to_owned()))
            .await
    }

    pub async fn set_archived(
        self: &Arc<Self>,
        chat: ChatId,
        archived: bool,
    ) -> Result<(), ChatError> {
        let (session, _sending) = self.locked_session(chat).await?;
        if archived && self.record(chat).await?.status.is_active() {
            return Err(ChatError::Busy);
        }
        if archived {
            self.no_review_runs(chat).await?;
        }
        let _launching = session.launching.lock().await;
        self.edit_label(chat, LabelEdit::Archive(archived)).await
    }

    pub(crate) fn store(&self) -> &Store {
        &self.store
    }

    /// Part of the archive policy invocation. The caller holds sending
    /// and launching, so neither the removed folder nor its process can
    /// be reused before unarchiving.
    pub(crate) async fn cleanup_archived_chat(&self, chat: ChatId) -> Result<(), ChatError> {
        let session = lock(&self.sessions).get(&chat).cloned();
        if let Some(session) = session {
            self.detach(&session).await;
        }
        self.remove_archived_worktree(chat).await
    }

    pub(crate) async fn edit_label(
        self: &Arc<Self>,
        chat: ChatId,
        edit: LabelEdit,
    ) -> Result<(), ChatError> {
        let record = self.record(chat).await?;
        if record.status == ChatStatus::Moving {
            return Err(ChatError::Moving);
        }
        let call = ToolCall {
            tool: String::new(),
            input: serde_json::Value::Null,
            project: Some(record.project),
            provenance: Provenance {
                chat: Some(chat),
                trigger: edit.trigger(),
                ..Provenance::default()
            },
            chat_mode: false,
            mode: Mode::Auto,
        };
        let invocation = InvocationId::new(self.store.ids().as_ref());
        match self
            .engine
            .invoke_tool(
                invocation,
                Arc::new(EditLabel::new(chat, self.clone(), edit)),
                call,
            )
            .await
        {
            Ok(CallResult::Succeeded(_)) => Ok(()),
            Ok(result) => Err(ChatError::Invalid(result.message_for_agent())),
            Err(error) => Err(ChatError::Invalid(error.to_string())),
        }
    }

    /// After a turn that left the chat without a name: asks the chat's own
    /// agent once, in a run without tools, and falls back to the words used
    /// most. It runs beside the chat, which stays usable; whoever names the
    /// chat first wins.
    fn name_if_pending(self: &Arc<Self>, session: &Arc<Session>) {
        let (service, session) = (Arc::clone(self), Arc::clone(session));
        self.runtime.spawn(async move {
            let Ok(_naming) = session.naming.try_lock() else {
                return;
            };
            let Ok(record) = service.record(session.chat).await else {
                return;
            };
            if !record.title_pending {
                return;
            }
            let (user, answer) = {
                let state = session.state.lock().await;
                let (mut user, mut answer) = (String::new(), String::new());
                for row in state.transcript.rows() {
                    let (side, text) = match row {
                        // A command alone names nothing.
                        Row::User { text, .. } if has_title_text(text) => (&mut user, text),
                        Row::Assistant {
                            text,
                            commentary: false,
                            ..
                        } => (&mut answer, text),
                        _ => continue,
                    };
                    side.push_str(text);
                    side.push('\n');
                }
                (user, answer)
            };
            // Without a subject yet the next turn names it.
            let Some(local) = local_name(&record.title, &user, &answer) else {
                return;
            };
            let said = tokio::select! {
                biased;
                () = session.naming_ended.cancelled() => return,
                said = service.ask_for_name(&session, &user, &answer) => said,
            };
            let name = said.unwrap_or(local);
            if service
                .record(session.chat)
                .await
                .is_ok_and(|record| record.title_pending)
            {
                let _ = service
                    .edit_label(session.chat, LabelEdit::Name(name))
                    .await;
            }
        });
    }

    async fn ask_for_name(
        &self,
        session: &Session,
        user: &str,
        answer: &str,
    ) -> Option<crate::title::ChatName> {
        use aitvaras_review::Model;
        let model = session.model();
        self.check_restricted(session.chat, &session.backend, &model)
            .await
            .ok()?;
        let launch = self.launcher.reviewer(&session.backend, &model)?;
        let project = session.project;
        let wanted = self
            .read(move |store| store.read(|conn| aitvaras_tools::glyphs::wanted(conn, project)))
            .await
            .unwrap_or_default();
        let prompt = name_prompt(user, answer, wanted.as_deref());
        let said = tokio::time::timeout(
            NAMING_TIMEOUT,
            aitvaras_review::agent::OneShot::new(launch).ask(prompt),
        )
        .await
        .ok()?
        .ok()?;
        parse_name(&said)
    }

    /// Sets the project's folder on this device. It must be an existing
    /// folder; `None` removes it.
    pub async fn set_folder(
        &self,
        project: ProjectId,
        path: Option<String>,
    ) -> Result<(), ChatError> {
        if let Some(path) = &path {
            let candidate = PathBuf::from(path);
            let is_dir = tokio::fs::metadata(&candidate)
                .await
                .map(|meta| meta.is_dir())
                .unwrap_or(false);
            if !candidate.is_absolute() || !is_dir {
                return Err(ChatError::Invalid("Choose an existing folder.".into()));
            }
        }
        let known = self
            .read(move |store| store.read(|conn| ops::get_project(conn, project)))
            .await?;
        if known.is_none() {
            return Err(ChatError::NotFound("project"));
        }
        self.store
            .write(move |ctx| chats::set_folder(ctx, project, path.as_deref()))
            .await?;
        Ok(())
    }

    /// The user chose a mode for the chat (Ask / Auto / Full access). It
    /// counts from the agent's next call, also during a turn, and new chats
    /// in the project start in it. Into Full access, it ends after the usual
    /// time ([`ChatService::set_full_access`]).
    ///
    /// Only the sandbox can't follow a running process: into Full access the
    /// turn stays inside it, out of Full access a turn outside it asks about
    /// every call until it ends, and its process with it. An idle agent
    /// outside the sandbox ends at once.
    pub async fn set_mode(&self, chat: ChatId, mode: Mode) -> Result<(), ChatError> {
        self.choose_mode(chat, ModeChoice::Mode(mode)).await
    }

    /// The user chose Full access for the chat with its usual end, or
    /// (`open`) until they turn it off. In a chat already in Full access
    /// this changes only when it ends.
    pub async fn set_full_access(&self, chat: ChatId, open: bool) -> Result<(), ChatError> {
        self.choose_mode(chat, ModeChoice::FullAccess { open })
            .await
    }

    /// The user turned Full access off: the chat goes back to the mode it
    /// had before. Does nothing outside Full access.
    pub async fn end_full_access(&self, chat: ChatId) -> Result<(), ChatError> {
        self.choose_mode(chat, ModeChoice::EndFullAccess).await
    }

    async fn choose_mode(&self, chat: ChatId, choice: ModeChoice) -> Result<(), ChatError> {
        // Serialize mode changes with Send and with each other, even when
        // another device has this chat open.
        let (session, _sending) = self.locked_session(chat).await?;
        let record = self.record(chat).await?;
        if record.status == ChatStatus::Moving {
            return Err(ChatError::Moving);
        }
        if record.reads_only {
            return Err(ChatError::Invalid(
                "A review only reads, so it has no other mode.".into(),
            ));
        }
        let was_full = record.mode == Mode::FullAccess;
        let mode = match choice {
            ModeChoice::Mode(mode) => mode,
            ModeChoice::FullAccess { .. } => Mode::FullAccess,
            ModeChoice::EndFullAccess if !was_full => return Ok(()),
            ModeChoice::EndFullAccess => record.mode_after_full_access(),
        };
        // A message held by the handover card was sent in the old mode and
        // runs in it: not at the card, not while its summary is written
        // and not after that failed does Full access start.
        if mode == Mode::FullAccess && !was_full && self.held_for_handover(&record).await? {
            return Err(ChatError::Invalid(
                "Answer the card first. Full access can start once the waiting message has been sent."
                    .into(),
            ));
        }
        // At its handover card the chat waits with no turn running: leaving
        // Full access ends the agent at once there, as in an idle chat.
        let turn_runs = record.status.is_active() && !self.waits_at_card(&session, &record).await;
        if turn_runs
            && choice == ModeChoice::Mode(Mode::FullAccess)
            && was_full
            && !record.full_access_ended(self.store.now_ms())
        {
            // Nothing to change, and what it was chosen for can't move under
            // a running agent.
            return Ok(());
        }
        if mode != Mode::FullAccess {
            // Off before it is stored: no call slips through meanwhile.
            self.follow_mode(
                &session,
                &ChatRecord {
                    mode,
                    ..record.clone()
                },
            );
        }
        let keeps_place = matches!(choice, ModeChoice::FullAccess { .. }) && was_full;
        if !turn_runs && !record.sandboxed() && !keeps_place && record.sandboxed_in(mode) {
            // End the idle process before the stored mode removes the
            // outside-sandbox badge.
            let _launching = session.launching.lock().await;
            self.detach(&session).await;
        }
        let stored = self
            .store
            .write(move |ctx| match choice {
                ModeChoice::Mode(mode) => chats::set_mode(ctx, chat, mode),
                ModeChoice::FullAccess { open } => chats::set_full_access(ctx, chat, open),
                ModeChoice::EndFullAccess => chats::turn_off_full_access(ctx, chat),
            })
            .await;
        let record = self.record(chat).await?;
        self.follow_mode(&session, &record);
        self.follow_children(chat).await;
        if !record.status.is_active() {
            // The turn ended meanwhile, still in the old mode.
            self.settle_sandbox(&session, &record).await;
        }
        Ok(stored?)
    }

    /// The chat's calls from now on are decided in `record`'s mode: the
    /// agent's own, those through the gateway, and those that wait for the
    /// user where Full access wouldn't have asked them.
    fn follow_mode(&self, session: &Session, record: &ChatRecord) {
        *lock(&session.mode) = LiveMode::of(record);
        self.apply_mode(session);
    }

    /// Tells the gateway and the policy what the chat's calls run under:
    /// again with every new process, and once one has ended.
    /// Not from a session the chat has no more: its mode is an old one, and
    /// would replace what the agent that runs now was given.
    fn apply_mode(&self, session: &Session) {
        if self.replaced(session) {
            return;
        }
        // Held to the end, so two of these can't finish in each other's
        // place.
        let live = lock(&session.mode);
        let full = live.mode == Mode::FullAccess;
        let left = live.sandboxed && session.runs_outside();
        let mode = if left && full { live.after } else { live.mode };
        session.set_tool_mode(live.capped(mode, self.store.now_ms()));
        self.engine.set_limit(session.chat, live.limit());
        let access = match live.until {
            _ if left => Some(FullAccess::LeftOutside),
            _ if !full => None,
            Some(until) => Some(FullAccess::Until(until)),
            None => Some(FullAccess::Open),
        };
        self.engine.set_full_access(session.chat, access);
    }

    /// Whether the chat's agent works inside Aitvaras's sandbox now, and
    /// whether the next turn will, where that differs: the sandbox changes
    /// only with the process (D14).
    pub fn sandbox(&self, record: &ChatRecord) -> (bool, Option<bool>) {
        let next = record.sandboxed_next();
        let running = lock(&self.sessions)
            .get(&record.id)
            .and_then(|session| *lock(&session.launched))
            .map(LaunchMode::sandboxed);
        let now = match running {
            Some(false) => false,
            Some(true) if record.status.is_active() => true,
            // Its agent still starts, with what the turn began with.
            None if record.status.is_active() => record.sandboxed(),
            _ => next,
        };
        (now, (now != next).then_some(next))
    }

    /// The user lets Pi leave the sandbox in a chat's Full access, or takes
    /// that back (local-models.md, "Full access"). Only between turns: the
    /// running agent can't move.
    pub async fn set_leaves_sandbox(&self, chat: ChatId, leaves: bool) -> Result<(), ChatError> {
        let (session, _sending) = self.locked_session(chat).await?;
        let record = self.record(chat).await?;
        if record.status == ChatStatus::Moving {
            return Err(ChatError::Moving);
        }
        if record.status.is_active() {
            return Err(ChatError::Busy);
        }
        if record.leaves_sandbox() == leaves {
            return Ok(());
        }
        // The idle process ends before the chat says where the next runs.
        let _launching = session.launching.lock().await;
        self.detach(&session).await;
        self.store
            .write(move |ctx| chats::set_leaves_sandbox(ctx, chat, leaves))
            .await?;
        Ok(())
    }

    /// Ends an agent that still runs outside the sandbox where the chat's
    /// mode doesn't any more: Full access was turned off, or ran out, during
    /// its turn. Called between turns, with the `sending` lock held.
    async fn settle_sandbox(&self, session: &Session, record: &ChatRecord) {
        if session.runs_outside() && record.sandboxed() {
            let _launching = session.launching.lock().await;
            self.detach(session).await;
            // The header said where it ran.
            self.store.announce(Change::Chats);
        }
    }

    /// Full access whose time is up ends: the chat goes back to its
    /// earlier mode, and an agent outside the sandbox ends first. Called
    /// with no turn running and the `sending` lock held.
    async fn end_ended_full_access(
        &self,
        session: &Session,
        record: ChatRecord,
    ) -> Result<ChatRecord, ChatError> {
        if !record.full_access_ended(self.store.now_ms()) {
            return Ok(record);
        }
        if !record.sandboxed() {
            let _launching = session.launching.lock().await;
            self.detach(session).await;
        }
        self.time_is_up(session, record.id).await
    }

    /// Stores that a chat's Full access has ended, and has its calls follow.
    async fn time_is_up(&self, session: &Session, chat: ChatId) -> Result<ChatRecord, ChatError> {
        self.store
            .write(move |ctx| chats::end_full_access(ctx, chat))
            .await?;
        let record = self.record(chat).await?;
        self.follow_mode(session, &record);
        self.follow_children(chat).await;
        Ok(record)
    }

    /// Ends Full access in chats whose time is up. A running turn goes on in
    /// the mode before: from its next call on it asks again (its calls went
    /// by the clock already), and an agent outside the sandbox ends with it.
    pub async fn end_full_access_sweep(&self) {
        let now = self.store.now_ms();
        let Ok(ended) = self
            .read(move |store| store.read(|conn| chats::full_access_ended(conn, now)))
            .await
        else {
            return;
        };
        for chat in ended {
            let Ok(record) = self.record(chat).await else {
                continue;
            };
            let Ok(kind) = parse_agent(record.running_agent()) else {
                continue;
            };
            let session = self.session(&record, kind);
            let Ok(_sending) = Arc::clone(&session.sending).try_lock_owned() else {
                // A turn is starting; it ends Full access itself.
                continue;
            };
            if !self.is_current(&session) {
                // Replaced just now; the next look comes at once.
                continue;
            }
            let Ok(record) = self.record(chat).await else {
                continue;
            };
            // At its handover card a chat waits with no turn running.
            let turn_runs =
                record.status.is_active() && !self.waits_at_card(&session, &record).await;
            if record.status == ChatStatus::Moving {
                continue;
            }
            let _ = if turn_runs {
                self.time_is_up(&session, chat).await
            } else {
                self.end_ended_full_access(&session, record).await
            };
        }
    }

    /// When the next Full access ends, to wake for it.
    pub async fn next_full_access_end(&self) -> Option<u64> {
        self.read(|store| store.read(chats::next_full_access_end))
            .await
            .ok()
            .flatten()
    }

    /// Add an Hour: Full access in the chat lasts an hour longer. Returns
    /// when it ends now.
    pub async fn add_full_access_hour(&self, chat: ChatId) -> Result<u64, ChatError> {
        let record = self.record(chat).await?;
        if record.status == ChatStatus::Moving {
            return Err(ChatError::Moving);
        }
        let (session, _sending) = self.locked_session(chat).await?;
        let ends = self
            .store
            .write(move |ctx| chats::extend_full_access(ctx, chat))
            .await?;
        self.follow_mode(&session, &self.record(chat).await?);
        self.follow_children(chat).await;
        Ok(ends)
    }

    // MARK: Moves

    /// Freezes an idle chat for a Move (D11): its idle agent ends, and Send
    /// and mode changes are refused until the Move commits or aborts.
    /// Refused while a turn runs or a card waits.
    pub async fn freeze(
        &self,
        chat: ChatId,
        move_id: uuid::Uuid,
        peer: &str,
    ) -> Result<ChatRecord, ChatError> {
        // Serialized with Send, so no turn starts while the chat freezes.
        let (session, _sending) = self.locked_session(chat).await?;
        let peer = peer.to_owned();
        let frozen = self
            .store
            .write(move |ctx| moves::freeze(ctx, move_id, chat, &peer))
            .await
            .map_err(|error| match error {
                StoreError::Refused("a turn is running") => ChatError::Busy,
                StoreError::Refused("the chat is already moving") => ChatError::Moving,
                other => other.into(),
            })?;
        let _launching = session.launching.lock().await;
        self.detach(&session).await;
        Ok(frozen)
    }

    /// The Move failed: the chat is unfrozen here. False when it wasn't
    /// open any more.
    pub async fn unfreeze(&self, move_id: uuid::Uuid) -> Result<bool, ChatError> {
        Ok(self
            .store
            .write(move |ctx| moves::abort(ctx, move_id))
            .await?)
    }

    /// The target has everything: the chat is gone from here. Idempotent;
    /// false when the Move was aborted (or isn't this peer's).
    pub async fn commit_move(&self, move_id: uuid::Uuid, peer: &str) -> Result<bool, ChatError> {
        let peer = peer.to_owned();
        let (committed, chat) = self
            .store
            .write(move |ctx| {
                let first = moves::get(ctx.conn(), move_id)?
                    .filter(|record| record.state == moves::MoveState::Offered);
                let committed = moves::commit(ctx, move_id, &peer)?;
                Ok((
                    committed,
                    first.filter(|_| committed).map(|record| record.chat),
                ))
            })
            .await?;
        if let Some(chat) = chat {
            self.follow_children(chat).await;
            let session = lock(&self.sessions).remove(&chat);
            if let Some(session) = session {
                session.flag_reviews.close();
                session.naming_ended.cancel();
                let _launching = session.launching.lock().await;
                self.detach(&session).await;
            }
            self.release_moved_worktree(chat).await;
            let attachments = self.attachments().clone();
            let _ = blocking(move || attachments.remove_chat(chat)).await;
            self.launcher.forget_chat(chat).await;
        }
        Ok(committed)
    }

    /// Deletes an idle chat and its transcript, leaving a tombstone so its
    /// mirrors go too (D11). Refused while a turn runs, a card waits or
    /// the chat moves.
    pub async fn delete(&self, chat: ChatId) -> Result<(), ChatError> {
        self.delete_idle(chat).await
    }

    /// Stops what the chat is doing, then deletes it. A CLI that doesn't stop
    /// leaves the chat as it is.
    pub async fn stop_and_delete(self: &Arc<Self>, chat: ChatId) -> Result<(), ChatError> {
        self.stop_and_delete_within(chat, STOPS_WITHIN).await
    }

    /// Its own time only for tests.
    pub async fn stop_and_delete_within(
        self: &Arc<Self>,
        chat: ChatId,
        within: Duration,
    ) -> Result<(), ChatError> {
        let deadline = tokio::time::Instant::now() + within;
        let mut changes = self.store.subscribe();
        loop {
            match self.delete_idle(chat).await {
                Err(ChatError::Busy) => {}
                done => return done,
            }
            // Its queue pauses too, so nothing starts in between.
            self.stop(chat).await?;
            while self.record(chat).await?.status.is_active() {
                match tokio::time::timeout_at(deadline, changes.recv()).await {
                    Ok(Ok(_) | Err(broadcast::error::RecvError::Lagged(_))) => {}
                    _ => return Err(ChatError::Invalid("The chat didn't stop.".into())),
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(ChatError::Invalid("The chat didn't stop.".into()));
            }
        }
    }

    async fn delete_idle(&self, chat: ChatId) -> Result<(), ChatError> {
        // Serialized with Send, so no turn starts while the chat goes.
        let (_session, _sending) = self.locked_session(chat).await?;
        let (drafted, children) = self
            .store
            .write(move |ctx| {
                let Some(record) = chats::get(ctx.conn(), chat)? else {
                    return Err(StoreError::NotFound("chat"));
                };
                if record.status.is_active() {
                    return Err(StoreError::Refused("a turn is running"));
                }
                if record.status == ChatStatus::Moving {
                    return Err(StoreError::Refused("the chat is already moving"));
                }
                let drafted = drafts::forget_chat(ctx, chat)?;
                let children = aitvaras_store::subchats::here(ctx.conn(), chat)?;
                aitvaras_store::mirrors::delete_own(ctx, chat)?;
                Ok((drafted, children))
            })
            .await
            .map_err(|error| match error {
                StoreError::Refused("a turn is running") => ChatError::Busy,
                StoreError::Refused("the chat is already moving") => ChatError::Moving,
                other => other.into(),
            })?;
        for child in children {
            self.follow_parent(child).await;
        }
        let session = lock(&self.sessions).remove(&chat);
        if let Some(session) = session {
            session.flag_reviews.close();
            session.naming_ended.cancel();
            let _launching = session.launching.lock().await;
            self.detach(&session).await;
        }
        // Its attachments go with it. One left behind by a failure here is
        // removed at the next start (`recover`).
        let attachments = self.attachments().clone();
        let _ = tokio::task::spawn_blocking(move || attachments.remove_chat(chat)).await;
        self.launcher.forget_chat(chat).await;
        self.discard_attachments(drafted).await;
        Ok(())
    }

    /// The stored transcript, row by row, for a Move.
    pub async fn export_rows(&self, chat: ChatId) -> Result<Vec<String>, ChatError> {
        let record = self.record(chat).await?;
        let rows = self
            .read(move |store| store.read(|conn| chats::range(conn, chat, 1, record.rows)))
            .await?;
        Ok(rows.into_iter().map(|row| row.json).collect())
    }

    /// The chat's live state (streaming text, open requests).
    pub fn live(&self, chat: ChatId) -> Live {
        lock(&self.sessions)
            .get(&chat)
            .map(|session| session.live())
            .unwrap_or_default()
    }

    /// Ends every agent process and its event loop. The app calls this when
    /// it quits; running turns are left as they are and become stopped at
    /// the next start ([`ChatService::recover`]).
    pub async fn shutdown(&self) {
        self.closing.cancel();
        let sessions: Vec<Arc<Session>> = lock(&self.sessions).drain().map(|(_, s)| s).collect();
        // A setup command has no other owner: it would outlive the app.
        for session in &sessions {
            session.cancel_turn();
        }
        for session in sessions {
            drop(session.setting_up.lock().await);
            lock(&session.hook_token).take();
            session.flag_reviews.close();
            session.naming_ended.cancel();
            let events = lock(&session.events).take();
            if let Some(events) = events {
                events.abort();
                let _ = events.await;
            }
            self.stop_approvals(&session, None).await;
            // An agent that still starts ends itself (`attach`), or is here
            // by then, with its tools.
            drop(session.launching.lock().await);
            // Its servers would outlive the app, too.
            let tools = lock(&session.tools).take();
            if let Some(tools) = tools {
                tools.connection.end().await;
            }
            let agent = lock(&session.agent).take();
            if let Some(agent) = agent {
                agent.shutdown().await;
            }
            let mut state = session.state.lock().await;
            self.finish_edits(&session, &mut state, None, false);
            let _ = self.flush(&session, &mut state).await;
        }
    }

    // MARK: Turns

    async fn run_turn(
        self: Arc<Self>,
        session: Arc<Session>,
        mut record: ChatRecord,
        mut turn_input: TurnInput,
        turn: u64,
    ) {
        // Not under `launching`: it can take minutes, and a new mode or the
        // archive waits for that lock.
        if session.agent().is_none() {
            let _setting_up = session.setting_up.lock().await;
            // Quitting ends it too, also in a chat that `shutdown` didn't
            // see yet.
            let stopped = self.closing.child_token();
            // Before the check: a Stop from here on finds it.
            *lock(&session.setup_stopped) = stopped.clone();
            let over = || !session.is_current(turn) || self.closing.is_cancelled();
            if over() {
                return;
            }
            self.set_up_worktree(&session, &record, stopped).await;
            if over() {
                return;
            }
        }
        let agent = {
            // A turn sent while an earlier (stopped) one still starts the
            // agent waits here and then uses that agent.
            let _launching = session.launching.lock().await;
            // Before the check: a Stop from here on finds this launch's.
            *lock(&session.launch_stopped) = self.closing.child_token();
            if !session.is_current(turn) || self.closing.is_cancelled() {
                return;
            }
            let web = self.web_access().await;
            let wanted = LaunchMode::of(&record, web, self.suggests().await);
            // Its web tools are off until the user said yes.
            // A review has none, whatever the answer.
            if web && !record.reads_only && record.mark.restricted && record.mark.web.is_none() {
                self.ask_about_sensitive(session.chat);
            }
            // The grant belongs to one input and one launch, even though
            // the gateway's ordinary tools can carry over to another turn.
            let new_title_grant = turn_input.facts.is_some() && lock(&session.tools).is_some();
            if session.agent().is_some()
                && (new_title_grant || self.launch_changed(&session, &record).await)
            {
                self.detach(&session).await;
            }
            if session.agent().is_none()
                && let Err(error) = self
                    .renew_session(&session, &mut record, wanted, turn_input.id)
                    .await
            {
                if session.is_current(turn) {
                    let notice = Marker::Notice(error.to_string());
                    self.end_turn(&session, Some(notice), ChatStatus::Failed)
                        .await;
                }
                return;
            }
            match session.agent() {
                Some(agent) => agent,
                None => match self
                    .attach(
                        &session,
                        &record,
                        turn_input
                            .facts
                            .as_ref()
                            .map(|_| turn_input.id.0.to_string()),
                    )
                    .await
                {
                    Ok(agent) => agent,
                    Err(message) => {
                        if session.is_current(turn) {
                            self.end_turn(
                                &session,
                                Some(Marker::Notice(message)),
                                ChatStatus::Failed,
                            )
                            .await;
                        }
                        return;
                    }
                },
            }
        };
        // Stopped while the agent started.
        if !session.is_current(turn) {
            return;
        }
        turn_input.catch_up = self.catch_up(&session).await;
        let instructions = turn_input.facts.take().filter(|_| {
            lock(&session.tools)
                .as_ref()
                .is_some_and(|tools| tools.told)
        });
        turn_input.facts = match (self.facts(&session), instructions) {
            (Some(facts), Some(instructions)) => Some(format!("{facts}\n{instructions}")),
            (facts, instructions) => facts.or(instructions),
        };
        let pending = if agent.takes_facts(&turn_input) {
            self.message_facts(&session, &mut turn_input).await;
            self.activity_facts(&session, &mut turn_input).await
        } else {
            BTreeSet::new()
        };
        let note = turn_input
            .catch_up
            .clone()
            .map(|note| (turn_input.id, note));
        // Last, so nothing that came into the chat meanwhile goes out with
        // this turn: every text for the agent has been read by now.
        if let Err(error) = self.check_turn(&session).await {
            if session.is_current(turn) {
                let notice = Marker::Notice(error.to_string());
                self.end_turn(&session, Some(notice), ChatStatus::Failed)
                    .await;
            }
            return;
        }
        if !session.hand_over(turn) {
            return;
        }
        let sent = agent.send(turn_input).await;
        if sent.is_ok() && session.is_current(turn) {
            lock(&session.overlaps)
                .pending
                .retain(|n| !pending.contains(n));
        }
        // Delivered once the provider acknowledges the input (chat.md).
        if let (Some(note), Ok(aitvaras_agents::CatchUp::Sent)) = (note, &sent) {
            *lock(&session.catch_up_sent) = Some(note);
        }
        if let Err(error) = sent
            && session.is_current(turn)
            && self.is_current(&session)
        {
            self.end_turn(
                &session,
                Some(Marker::Notice(format!(
                    "{} didn't take the message: {error}",
                    agent_title(session.kind)
                ))),
                ChatStatus::Failed,
            )
            .await;
        }
    }

    /// Watches the hooks the chat worktree and checkout use when those
    /// hooks are in agent-writable folders (#227, #242). Existing baselines
    /// come from the previous turn's end, including for autonomous turns.
    async fn note_repository(&self, session: &Session, chat: ChatId, project: ProjectId) {
        *lock(&session.turn_branch) = None;
        let mut folders = Vec::new();
        let working = self.chat_folder(chat, project).await.ok();
        if let Some(folder) = &working {
            folders.push(folder.clone());
        }
        if let Ok(checkout) = self.folder(project).await
            && !folders.contains(&checkout)
        {
            folders.push(checkout);
        }
        let launch_folders = self.launch_folders.read().await.clone();
        let Some(roots) = changes::hook_roots(&self.store, &launch_folders).await else {
            return;
        };
        let mut dirs: Vec<PathBuf> = Vec::new();
        let mut unverified = false;
        for folder in folders {
            let Ok(repo) = self.git.open(&folder).await else {
                continue;
            };
            // Sample once while we already hold the repository lock. A
            // presence request from a peer must never start git commands.
            if Some(&folder) == working.as_ref() {
                let branch = repo.branch(&folder).await;
                *lock(&session.turn_branch) = branch;
            }
            match repo.hooks_policy(Some(&roots)).await {
                crate::git::HookPolicy::Skip(dir) if !dirs.contains(&dir) => dirs.push(dir),
                crate::git::HookPolicy::Unknown => unverified = true,
                _ => {}
            }
        }
        // Only a folder without a baseline is read now.
        let before = lock(&session.hooks).clone();
        // A lookup failure supplies no new identity for this folder.
        if unverified {
            for snapshot in &before {
                if !dirs.iter().any(|dir| dir == snapshot.dir()) {
                    dirs.push(snapshot.dir().to_path_buf());
                }
            }
        }
        let mut next = Vec::new();
        for dir in dirs {
            match before.iter().find(|snapshot| snapshot.dir() == dir) {
                Some(kept) => next.push(kept.clone()),
                None => {
                    if let Some(snapshot) = crate::git::HooksSnapshot::take(dir).await {
                        next.push(snapshot);
                    }
                }
            }
        }
        *lock(&session.hooks) = next;
    }

    /// The notices for hook files created or changed since the baseline,
    /// one per hooks folder; now is the next turn's baseline.
    async fn hooks_notices(&self, session: &Session) -> Vec<Marker> {
        let baseline = lock(&session.hooks).clone();
        let mut next = Vec::new();
        let mut notices = Vec::new();
        for before in baseline {
            let Some(now) = before.again().await else {
                continue;
            };
            let changed = now.changed_since(&before);
            next.push(now);
            if changed.is_empty() {
                continue;
            }
            let shown: Vec<&str> = changed.iter().take(5).map(String::as_str).collect();
            let more = changed.len().saturating_sub(shown.len());
            notices.push(Marker::Notice(format!(
                "New or changed git hooks since the previous turn ended, in {}: {}{}. Hooks \
                 there run with your rights when you commit or push in a terminal or another \
                 git client, outside the sandbox. Look at them first; Aitvaras's own Commit \
                 and Push skip them.",
                before.dir().display(),
                shown.join(", "),
                if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                }
            )));
        }
        *lock(&session.hooks) = next;
        notices
    }

    /// The stored catch-up note (after a Move), until the agent got it.
    async fn catch_up(&self, session: &Session) -> Option<String> {
        let chat = session.chat;
        self.read(move |store| store.read(|conn| moves::catch_up(conn, chat)))
            .await
            .ok()
            .flatten()
    }

    /// The fact line every turn starts with: where the agent runs, and in
    /// which mode.
    fn facts(&self, session: &Session) -> Option<String> {
        let context = self.context.get();
        let facts = match (context, lock(&session.cwd).clone()) {
            (Some(context), Some(cwd)) => context.facts(&cwd),
            _ => None,
        };
        let worktree = lock(&session.worktree_note).clone();
        let launched = context.and_then(|_| *lock(&session.launched));
        let mode = launched.map(|launched| {
            let mode = session.call_mode(self.store.now_ms());
            crate::launcher::mode_note(mode, launched.sandboxed())
        });
        let parts: Vec<String> = [facts, worktree, mode].into_iter().flatten().collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }

    /// Ends the chat's agent and its event loop between turns; the next turn
    /// starts it again and resumes its session.
    async fn detach(&self, session: &Session) {
        lock(&session.hook_token).take();
        let events = lock(&session.events).take();
        // From the session's own event task (a turn's end that starts the
        // next one): aborting it would stop the caller. It ends by itself
        // once the agent is no longer the session's (`events`).
        if let Some(events) = events
            && tokio::task::try_id() != Some(events.id())
        {
            events.abort();
            let _ = events.await;
        }
        drop(lock(&session.tools).take());
        let agent = lock(&session.agent).take();
        // What it was given and hasn't read is still in the queue.
        lock(&session.steered).clear();
        *lock(&session.launched) = None;
        self.apply_mode(session);
        if let Some(agent) = agent {
            agent.shutdown().await;
        }
    }

    /// Whether the next turn needs the agent started again: something it was
    /// launched with has changed since.
    async fn launch_changed(&self, session: &Session, record: &ChatRecord) -> bool {
        let wanted = LaunchMode::of(record, self.web_access().await, self.suggests().await);
        let instructions = self.project_instructions(session.project).await;
        let hosts = self.project_hosts(session.project).await;
        let search = self.has_search(&session.backend).await;
        // Removed while its agent stayed up between turns: that one ends,
        // and starting again says why it can't.
        let usable = self.check_account(&session.backend).await.is_ok();
        *lock(&session.launched) != Some(wanted)
            || *lock(&session.launched_model) != Some(record.running_model())
            || *lock(&session.launched_instructions) != instructions
            || *lock(&session.launched_hosts) != hosts
            || session.launched_search.load(Ordering::SeqCst) != search
            || session.launched_proposes.load(Ordering::SeqCst) != record.proposes()
            || *lock(&session.launched_program) != self.launcher.runs(session.kind)
            || !usable
            || (record.mark.restricted && !session.launched_local.load(Ordering::SeqCst))
    }

    /// Starts the chat's agent (resuming its native session if it has one)
    /// and its event loop.
    async fn attach(
        self: &Arc<Self>,
        session: &Arc<Session>,
        record: &ChatRecord,
        title_input: Option<String>,
    ) -> Result<Arc<dyn Agent>, String> {
        self.check_account(&session.backend)
            .await
            .map_err(|error| error.to_string())?;
        let cwd = self.chat_folder(session.chat, session.project).await?;
        *lock(&session.worktree_note) = match self.worktree_note(session.chat).await {
            Some(note) => Some(note),
            None => self.folder_note(session, &cwd).await,
        };
        let start = match &record.session {
            Some(native) => SessionStart::Resume {
                session: native.clone(),
            },
            None => SessionStart::New,
        };
        // The mode as it is now: the user may have changed it since the turn
        // began.
        let current = self.record(session.chat).await.ok();
        let mut mode = LaunchMode::of(
            current.as_ref().unwrap_or(record),
            self.web_access().await,
            self.suggests().await,
        );
        // A turn sent in a sandboxed mode runs inside, whatever was picked
        // since.
        mode.leaves_sandbox &= !record.sandboxed();
        let turn = session
            .state
            .lock()
            .await
            .edit_turn
            .as_ref()
            .map(|turn| turn.input.clone());
        let (calls, state) = watch::channel(CallState {
            mode: mode.mode,
            turn,
        });
        let instructions = self.project_instructions(session.project).await;
        let hosts = self.project_hosts(session.project).await;
        let search = self.has_search(&session.backend).await;
        let launch = ChatLaunch {
            hosts: hosts.clone(),
            instructions: instructions.clone(),
            account: session.backend.account().map(str::to_owned),
            edit_hook: Some(self.edit_hook(session)),
            chat: session.chat,
            project: session.project,
            state,
            title_input,
            reviewer: self.gateway_reviewer(session, &cwd, &record.running_model().0),
            model: record.running_model().0,
            effort: record.running_model().1,
            stopped: lock(&session.launch_stopped).clone(),
            // As it is now: a restricted chat's agent starts only on a local
            // model. Unreadable counts as restricted.
            mark: current.as_ref().map_or(Mark::UNKNOWN, |now| now.mark),
            subchat: record.parent.is_some(),
            proposes: record.proposes(),
        };
        // As the sandbox knows it: the hook guard and the overlap warnings
        // compare with it.
        let launch_cwd = real_folder(&cwd).await?;
        let list_folder = self.list_folder(session, &launch_cwd).await;
        if !self.launch_folders.read().await.contains(&launch_cwd) {
            self.launch_folders.write().await.insert(launch_cwd.clone());
        }
        // Before the launch: a copy that changes meanwhile starts it again.
        let program = self.launcher.runs(session.kind);
        let Launched {
            agent,
            connection,
            missing_tools,
            told_tools,
            local,
            window,
        } = tokio::select! {
            launched = self
                .launcher
                .launch_chat(session.kind, &launch_cwd, start, mode, &launch) => {
                launched.map_err(|error| error.to_string())?
            }
            // Quitting: the process of a launch that is dropped ends.
            () = self.closing.cancelled() => return Err("Aitvaras is closing.".into()),
        };
        if let Some(connection) = connection {
            let cards = self
                .runtime
                .spawn(supervised({
                    let (service, session) = (Arc::clone(self), Arc::clone(session));
                    move || {
                        let changes = service.store.subscribe();
                        Arc::clone(&service).watch_cards(Arc::clone(&session), changes)
                    }
                }))
                .abort_handle();
            let state = session.state.lock().await;
            *lock(&session.tools) = Some(Tools {
                connection,
                told: told_tools,
                state: calls,
                said_missing: false,
                cards,
            });
            // A turn that began while the agent started.
            if let Some(turn) = &state.edit_turn {
                session.allow_tool_calls(&turn.input);
            }
        }
        if let Some(reason) = missing_tools {
            let _ = self.notice(session.chat, &missing_notice(&reason)).await;
        }
        // A new process: wake-ups an earlier one set are the core's to fire.
        lock(&session.wakeup_calls).clear();
        lock(&session.own_wakeups).clear();
        session.launched_local.store(local, Ordering::SeqCst);
        *lock(&session.launched_model) = Some(record.running_model());
        let (agent_name, (model, _)) = (session.backend.name(), record.running_model());
        let (chat, store) = (session.chat, self.store.clone());
        // Nothing waits for it, least of all the message.
        self.runtime.spawn(async move {
            let launched =
                store.write(move |ctx| meters::launched(ctx, chat, (&agent_name, &model), window));
            let _ = launched.await;
        });
        *lock(&session.launched) = Some(mode);
        // After what it runs on: a waiting message is checked against that.
        *lock(&session.agent) = Some(agent.clone());
        session
            .untouched
            .store(record.session.is_none(), Ordering::SeqCst);
        *lock(&session.launched_instructions) = instructions;
        *lock(&session.launched_hosts) = hosts;
        session.launched_search.store(search, Ordering::SeqCst);
        session
            .launched_proposes
            .store(record.proposes(), Ordering::SeqCst);
        *lock(&session.launched_program) = program;
        *lock(&session.cwd) = Some(launch_cwd.clone());
        *lock(&session.list_folder) = list_folder;
        *lock(&session.launch_root) = Some(launch_cwd);
        *lock(&session.shell) = Shell::default();
        // The mode may have changed while the agent started: its calls
        // follow the change, and the header says where this process runs.
        self.apply_mode(session);
        if let Ok(now) = self.record(session.chat).await
            && self.sandbox(&now).1.is_some()
        {
            self.store.announce(Change::Chats);
        }
        let service = Arc::clone(self);
        let events_session = Arc::clone(session);
        let events_agent = agent.clone();
        let handle = self.runtime.spawn(async move {
            let events = Arc::clone(&service).events(events_session.clone(), events_agent.clone());
            if caught(events).await.is_err() {
                // Or none any more: the agent had ended, and what follows
                // its end broke.
                let still = || {
                    events_session
                        .agent()
                        .is_none_or(|current| Arc::ptr_eq(&current, &events_agent))
                };
                service.turn_broke(&events_session, still).await;
            }
        });
        *lock(&session.events) = Some(handle);
        Ok(agent)
    }

    /// Refuses an account that was removed, or was never set up here. The
    /// first account of a CLI needs no entry: its home is Aitvaras's own.
    pub(super) async fn check_account(&self, backend: &Backend) -> Result<(), ChatError> {
        let name = backend.name();
        let account = self
            .read(move |store| store.read(|conn| aitvaras_store::accounts::get(conn, &name)))
            .await?;
        let gone = match account {
            Some(account) if !account.removed => return Ok(()),
            None if backend.account().is_none() => return Ok(()),
            Some(_) => "was removed",
            // A chat that moved here from the device that has it.
            None => "isn't set up on this device",
        };
        Err(ChatError::Invalid(format!(
            "This {} account {gone}. Pick another agent to continue.",
            agent_title(backend.kind)
        )))
    }

    /// The user's "Web access" setting (D36). A change restarts the agent
    /// at the next turn, as a new mode does. Off if it can't be read.
    async fn web_access(&self) -> bool {
        self.web_setting().await.unwrap_or(false)
    }

    async fn web_setting(&self) -> Result<bool, StoreError> {
        let id = aitvaras_model::settings::id::WEB_ACCESS;
        self.read(move |store| store.read(|conn| aitvaras_store::settings::value(conn, id, None)))
            .await
            .map(|on| on == true)
    }

    /// The user's "Suggest next messages" setting.
    async fn suggests(&self) -> bool {
        let id = aitvaras_model::settings::id::SUGGEST_MESSAGES;
        self.read(move |store| store.read(|conn| aitvaras_store::settings::value(conn, id, None)))
            .await
            .is_ok_and(|on| on == true)
    }

    /// What the user tells agents in this project. Unreadable counts as
    /// none: the chat still starts.
    async fn project_instructions(&self, project: ProjectId) -> String {
        self.read(move |store| store.read(|conn| ops::project_settings(conn, project)))
            .await
            .map(|settings| settings.instructions)
            .unwrap_or_default()
    }

    /// Whether an agent on `backend` gets the web search tool, if its chat
    /// has web access.
    async fn has_search(&self, backend: &Backend) -> bool {
        backend.kind == AgentKind::Pi
            && self
                .read(|store| store.read(aitvaras_store::web_search::get))
                .await
                .is_ok_and(|service| service.is_some())
    }

    /// The hosts the user always allows in this project (D31). Unreadable
    /// counts as none: their commands ask again.
    async fn project_hosts(&self, project: ProjectId) -> Vec<String> {
        self.read(move |store| {
            store.read(|conn| aitvaras_tools::network::project_hosts(conn, project))
        })
        .await
        .unwrap_or_default()
    }

    /// Where the project's chats run: its folder on this device, or for
    /// General a folder Aitvaras keeps in its own state directory.
    pub async fn folder(&self, project: ProjectId) -> Result<PathBuf, String> {
        let stored = self
            .read(move |store| store.read(|conn| chats::folder(conn, project)))
            .await
            .map_err(|error| error.to_string())?;
        if let Some(path) = stored {
            let path = PathBuf::from(path);
            let is_dir = tokio::fs::metadata(&path)
                .await
                .map(|meta| meta.is_dir())
                .unwrap_or(false);
            if !is_dir {
                return Err(format!(
                    "The project's folder ({}) isn't there any more. Choose its folder again.",
                    path.display()
                ));
            }
            return Ok(path);
        }
        if project == ProjectId::GENERAL {
            let path = general_folder(&self.workspace);
            tokio::fs::create_dir_all(&path)
                .await
                .map_err(|error| format!("Can't create General's folder: {error}"))?;
            return Ok(path);
        }
        Err("This project has no folder on this device yet. Choose one first.".into())
    }

    async fn events(self: Arc<Self>, session: Arc<Session>, agent: Arc<dyn Agent>) {
        let mut flush_at: Option<Instant> = None;
        let mut failure: Option<FailureKind> = None;
        loop {
            let look_at = lock(&session.pulse).next(self.quiet_after(), Instant::now());
            let event = tokio::select! {
                event = agent.next_event() => event,
                () = until(flush_at) => {
                    self.flush_now(&session).await;
                    flush_at = None;
                    continue;
                }
                () = until(look_at) => {
                    self.check_pulse(&session, agent.as_ref());
                    continue;
                }
                () = session.began.notified() => {
                    self.check_pulse(&session, agent.as_ref());
                    continue;
                }
            };
            let Some(event) = event else { break };
            lock(&session.pulse).event(&event, Instant::now());
            self.check_pulse(&session, agent.as_ref());
            if matches!(
                event,
                AgentEvent::Retrying { .. } | AgentEvent::Compacting { .. }
            ) {
                continue;
            }
            if let AgentEvent::Exited { failure: f } = &event {
                failure = *f;
            }
            let native = matches!(
                event,
                AgentEvent::TurnStarted {
                    origin: TurnOrigin::Autonomous(_)
                }
            );
            let event = match event {
                AgentEvent::TurnUnread { inputs } => {
                    let state = session.state.lock().await;
                    // Its message may have been taken back before a turn
                    // here began with it. What runs now is another one.
                    if !state.edit_turn.as_ref().is_some_and(|turn| {
                        inputs.iter().any(|input| turn.input == input.0.to_string())
                    }) {
                        continue;
                    }
                    // The user sends it again with Retry.
                    AgentEvent::TurnEnded {
                        inputs: Vec::new(),
                        outcome: TurnOutcome::Interrupted,
                        without_answer: false,
                        fork_point: None,
                    }
                }
                event => event,
            };
            let ended_turn = matches!(event, AgentEvent::TurnEnded { .. });
            // A moment the running turn may take what it couldn't before.
            let steers = matches!(
                event,
                AgentEvent::InputAccepted { .. }
                    | AgentEvent::TurnStarted { .. }
                    | AgentEvent::ToolStarted { .. }
                    | AgentEvent::ToolFinished { .. }
                    | AgentEvent::RequestResolved { .. }
                    | AgentEvent::Compacted { .. }
            );
            let flush = self.handle(&session, &agent, event).await;
            if (native || ended_turn)
                && session
                    .agent()
                    .is_none_or(|current| !Arc::ptr_eq(&current, &agent))
            {
                // A rejected native start retired this process, or the end
                // of its turn did (Full access ran out before the next one).
                // Its trailing events must not finish a turn on the
                // replacement process.
                return;
            }
            if steers && session.steer_waits.load(Ordering::SeqCst) {
                self.kick_queue(session.chat);
            }
            if flush {
                self.flush_now(&session).await;
                self.update_live(&session).await;
                flush_at = None;
            } else if flush_at.is_none() {
                flush_at = Some(Instant::now() + FLUSH_EVERY);
            }
        }
        self.flush_now(&session).await;
        // The CLI is gone, and with it every request it asked.
        self.stop_approvals(&session, None).await;
        // The next Send starts it again with its session.
        {
            let mut current = lock(&session.agent);
            if current.as_ref().is_some_and(|a| Arc::ptr_eq(a, &agent)) {
                *current = None;
                lock(&session.steered).clear();
                *lock(&session.launched) = None;
                drop(lock(&session.tools).take());
            }
        }
        if self
            .record(session.chat)
            .await
            .is_ok_and(|r| r.status.is_active())
        {
            let failure = failure.unwrap_or(FailureKind::Crashed);
            self.end_turn(
                &session,
                Some(Marker::Stopped(TurnOutcome::Failed(failure))),
                ChatStatus::Failed,
            )
            .await;
        }
    }

    /// A card for one of the chat's tool calls makes the chat wait for the
    /// user, like a card the CLI asked for; its answer lets it run again.
    async fn watch_cards(
        self: Arc<Self>,
        session: Arc<Session>,
        mut changes: broadcast::Receiver<Change>,
    ) {
        let chat = session.chat;
        let mut waiting = false;
        // The cards that were open at the last look.
        let mut open: Vec<CardId> = Vec::new();
        loop {
            let relevant = match changes.recv().await {
                Ok(Change::Approvals) => true,
                // Something else may have set the status meanwhile.
                Ok(Change::Chats) => waiting,
                Ok(_) => false,
                Err(broadcast::error::RecvError::Lagged(_)) => true,
                Err(broadcast::error::RecvError::Closed) => return,
            };
            if !relevant {
                continue;
            }
            let before = open.clone();
            let read = self
                .read(move |store| {
                    store.read(|conn| {
                        let mut cards = approvals::pending(conn)?;
                        cards.retain(|card| card.provenance.chat == Some(chat));
                        let now: Vec<CardId> = cards.iter().map(|card| card.id).collect();
                        let mut expired = Vec::new();
                        for id in before.iter().filter(|id| !now.contains(id)) {
                            expired.extend(
                                approvals::get(conn, *id)?
                                    .filter(|card| card.state == CardState::Expired),
                            );
                        }
                        let status = chats::get(conn, chat)?.map(|record| record.status);
                        Ok((now, expired, status))
                    })
                })
                .await;
            let Ok((now, expired, status)) = read else {
                continue;
            };
            let card = !now.is_empty();
            open = now;
            for card in expired {
                // The card is gone, so the chat says why.
                let agent = crate::bridge::agent_title(session.kind);
                let text = format!(
                    "{agent} stopped waiting for your answer, so this didn't run: {}",
                    card.summary
                );
                let mut state = session.state.lock().await;
                state.transcript.add_note(Marker::Notice(text));
                let _ = self.flush(&session, &mut state).await;
            }
            let was_waiting = std::mem::replace(&mut waiting, card);
            let wrong = match status {
                Some(ChatStatus::Running) => card,
                Some(ChatStatus::NeedsYou) => was_waiting && !card,
                _ => false,
            };
            if !wrong {
                continue;
            }
            // A question about sensitive text can be open with no turn
            // running, such as at the handover card.
            let turn = session.state.lock().await.edit_turn.is_some();
            let session = Arc::clone(&session);
            let _ = self
                .store
                .write(move |ctx| {
                    // Checked again in the write: an answer or the end of
                    // the turn may have come first.
                    let Some(record) = chats::get(ctx.conn(), chat)? else {
                        return Ok(());
                    };
                    let card = approvals::waits_in_chat(ctx.conn(), chat)?;
                    let asked = lock(&session.live).asks_the_user();
                    let status = match record.status {
                        ChatStatus::Running if card => ChatStatus::NeedsYou,
                        ChatStatus::NeedsYou if !card && !asked && turn => ChatStatus::Running,
                        _ => return Ok(()),
                    };
                    chats::set_status(ctx, chat, status, None)?;
                    Ok(())
                })
                .await;
        }
    }

    /// Applies one event. Returns whether it must be stored at once.
    async fn handle(
        self: &Arc<Self>,
        session: &Arc<Session>,
        agent: &Arc<dyn Agent>,
        event: AgentEvent,
    ) -> bool {
        let chat = session.chat;
        let event = self.with_its_limit(session, event).await;
        let mode = session.call_mode(self.store.now_ms());
        if let AgentEvent::InputAccepted { input }
        | AgentEvent::Message {
            role: aitvaras_agents::Role::User,
            input: Some(input),
            ..
        } = &event
        {
            session.untouched.store(false, Ordering::SeqCst);
            self.joined(session, *input).await;
            self.acknowledge(session, *input).await;
            self.catch_up_acknowledged(session, *input).await;
        }
        // Aitvaras's own step list goes out together with the next action,
        // which decides whether the thinking may be kept (a memory's isn't).
        let steps = match &event {
            AgentEvent::PlanUpdated { .. } => session.kind != AgentKind::Codex,
            AgentEvent::ToolStarted { name, .. } => aitvaras_agents::steps::is_call(name),
            _ => false,
        };
        // Keep the panel's bounded summary with the action that replaces it.
        let summary = if !steps
            && matches!(
                event,
                AgentEvent::TurnStarted { .. }
                    | AgentEvent::Message { .. }
                    | AgentEvent::PlanUpdated { .. }
                    | AgentEvent::ToolStarted { .. }
                    | AgentEvent::Request { .. }
                    | AgentEvent::TurnEnded { .. }
                    | AgentEvent::Exited { .. }
            ) {
            std::mem::take(&mut lock(&session.live).thinking)
        } else {
            String::new()
        };
        match &event {
            AgentEvent::SessionStarted { session: native } => {
                let native = native.clone();
                let _ = self
                    .store
                    .write(move |ctx| chats::set_session(ctx, chat, &native))
                    .await;
                return false;
            }
            AgentEvent::TextDelta { .. } => {
                session.state.lock().await.transcript.apply(&event);
                self.update_live(session).await;
                return false;
            }
            AgentEvent::Usage(usage) => {
                let (context, speed) = (usage.context(), usage.tokens_per_second);
                if context.is_some() || speed.is_some() {
                    let (agent, model) = (session.backend.name(), session.model());
                    let _ = self
                        .store
                        .write(move |ctx| {
                            meters::report(ctx, chat, (&agent, &model), context, speed)
                        })
                        .await;
                }
                return false;
            }
            AgentEvent::ContextAdded { bytes } => {
                let mut live = lock(&session.live);
                live.added_context_bytes = live.added_context_bytes.saturating_add(*bytes);
                drop(live);
                self.store.announce(Change::Chat(chat));
                return false;
            }
            AgentEvent::Compacted { .. } => {
                session.state.lock().await.transcript.apply(&event);
                lock(&session.live).added_context_bytes = 0;
                let _ = self
                    .store
                    .write(move |ctx| meters::compacted(ctx, chat))
                    .await;
                return true;
            }
            AgentEvent::Setup(report) => {
                session.state.lock().await.transcript.apply(&event);
                let failed = failed_to_connect(&report.mcp_servers)
                    && lock(&session.tools)
                        .as_mut()
                        .is_some_and(|tools| !std::mem::replace(&mut tools.said_missing, true));
                if failed {
                    let _ = self
                        .notice(
                            chat,
                            &missing_notice(&format!(
                                "{} couldn't connect to them",
                                agent_title(session.kind)
                            )),
                        )
                        .await;
                }
                return false;
            }
            AgentEvent::InputsCarried { inputs } => {
                lock(&session.carried).clone_from(inputs);
                return false;
            }
            AgentEvent::RateLimit(limit) => {
                if !limit.limits.is_empty() {
                    let (agent, limits) = (session.backend.name(), limit.limits.clone());
                    // A failed write costs the turn nothing.
                    let _ = self
                        .store
                        .write(move |ctx| {
                            usage::record(ctx, &agent, limits)?;
                            flow::replan(ctx, &agent)
                        })
                        .await;
                }
                session.state.lock().await.transcript.apply(&event);
                return false;
            }
            AgentEvent::ThinkingDelta { text, .. } => {
                think(&mut lock(&session.live).thinking, text);
                self.store.announce(Change::Chat(chat));
                return false;
            }
            AgentEvent::ToolOutput { .. } => {
                session.state.lock().await.transcript.apply(&event);
                return false;
            }
            AgentEvent::TurnStarted {
                origin: TurnOrigin::Autonomous(reason),
            } => {
                let _sending = session.sending.lock().await;
                let record = self.record(chat).await.ok();
                // Whether a turn runs that this start belongs to. A chat
                // that only waits at its handover card has none (#412):
                // what an idle chat does before an own turn happens there
                // too, or that turn would run in a Full access the user
                // left at the card, or one whose time is over.
                let turn_runs = match &record {
                    Some(r) => r.status.is_active() && !self.waits_at_card(session, r).await,
                    None => false,
                };
                // The open turn is the agent's from now on, also before its
                // message went out: a Stop goes to the agent.
                lock(&session.unsent).take();
                // Full access was turned off, and the agent outside the
                // sandbox didn't end with its turn (a Stop it didn't take).
                if let Some(record) = record.as_ref().filter(|_| !turn_runs) {
                    self.settle_sandbox(session, record).await;
                }
                // Leaving Full access ended this process: its turn doesn't run.
                let retired = session
                    .agent()
                    .is_none_or(|current| !Arc::ptr_eq(&current, agent));
                // Full access ran out between turns: the CLI's own turn
                // doesn't run outside the sandbox either.
                let ended = record
                    .as_ref()
                    .is_some_and(|r| r.full_access_ended(self.store.now_ms()) && !turn_runs);
                if ended {
                    let _ = self.time_is_up(session, chat).await;
                    self.store.announce(Change::Chat(chat));
                }
                if ended
                    || retired
                    || record.as_ref().is_none_or(|r| {
                        r.archived || r.automation_paused || r.status == ChatStatus::Moving
                    })
                {
                    // Background activity can be reported inside an explicit
                    // Continue. Leave that user-initiated turn in control.
                    if !turn_runs {
                        session.stop_tool_calls();
                        lock(&session.hook_token).take();
                        lock(&session.tools).take();
                        lock(&session.agent).take();
                        lock(&session.launched).take();
                        lock(&session.own_wakeups).clear();
                        agent.shutdown().await;
                    }
                    return false;
                }
                // The mode may have changed during the turn before.
                if let Some(record) = &record {
                    self.follow_mode(session, record);
                }
                // The previous turn's end left a baseline; this adds one for
                // a hooks folder git uses now (core.hooksPath changed).
                self.note_repository(session, session.chat, session.project)
                    .await;
                // In a stopped or failed chat the queue stays paused after
                // this turn completes (chat.md, "Queue"). The turn had no
                // message, so there is nothing to retry.
                // Inside the user's running turn (background work showing
                // up), that turn's Retry stays.
                let status = record.map(|record| record.status);
                let paused = matches!(status, Some(ChatStatus::Stopped | ChatStatus::Failed));
                // At the handover card no turn runs: a turn started there
                // is the agent's own, not part of the user's last one.
                let own_turn = !turn_runs;
                let _ = self
                    .store
                    .write(move |ctx| {
                        if paused {
                            turns::set_queue_paused(ctx, chat, true)?;
                        }
                        if own_turn {
                            turns::set_last_input(ctx, chat, None)?;
                        }
                        Ok(())
                    })
                    .await;
                let mut state = session.state.lock().await;
                state.transcript.apply(&event);
                let trigger = if *reason == WakeReason::Scheduled {
                    Trigger::Schedule
                } else {
                    Trigger::Agent
                };
                if state.edit_turn.is_none()
                    && self
                        .begin_edits(session, &mut state, mode, None, trigger, None)
                        .await
                        .is_err()
                {
                    drop(state);
                    let stop = tokio::time::timeout(pulse::STOP_WAIT, agent.interrupt());
                    if !matches!(stop.await, Ok(Ok(()))) {
                        agent.shutdown().await;
                    }
                    self.end_turn(
                        session,
                        Some(Marker::Notice(
                            "Couldn't save the start of this turn.".into(),
                        )),
                        ChatStatus::Failed,
                    )
                    .await;
                }
                drop(_sending);
                self.native_trigger_fired(session, *reason, own_turn).await;
                return true;
            }
            AgentEvent::Request { id, kind, .. } => {
                let warnings = match kind {
                    RequestKind::Approval { tool, input } => session.warnings(tool, input),
                    _ => Vec::new(),
                };
                let seq = {
                    let mut state = session.state.lock().await;
                    state.apply_with_summary(&event, summary);
                    state.transcript.warn(&event, &warnings);
                    let base = state.base;
                    state
                        .transcript
                        .rows()
                        .iter()
                        .rposition(|row| matches!(row, Row::Card { request, .. } if request == id))
                        .map(|index| base + 1 + index as u64)
                };
                if self.refuse_in_review(session, agent, id, kind, seq).await {
                    return true;
                }
                let listed = match kind {
                    RequestKind::Approval { tool, input } => {
                        self.listed(session, tool, input).await
                    }
                    _ => Listed::default(),
                };
                let pending = {
                    let mut approvals = lock(&session.approvals);
                    if !approvals.accepting {
                        return true;
                    }
                    matches!(kind, RequestKind::Approval { .. }).then(|| {
                        let pending = PendingApproval {
                            invocation: InvocationId::new(self.store.ids().as_ref()),
                            gate: Arc::new(ApprovalGate::default()),
                        };
                        approvals.calls.insert(id.clone(), pending.clone());
                        pending
                    })
                };
                let prepared = match (&pending, kind) {
                    (Some(pending), RequestKind::Approval { tool, input }) => {
                        Some(self.prepare_approval(
                            session, agent, mode, id, pending, tool, input, warnings, listed,
                        ))
                    }
                    _ => None,
                };
                let with_parent = match kind {
                    RequestKind::Questions { .. } if self.asks_parent(session).await => {
                        Some(self.store.ids().new_uuid())
                    }
                    _ => None,
                };
                let reviewing = prepared
                    .as_ref()
                    .is_some_and(|policy| policy.review.is_some())
                    .then(|| Reviewing {
                        stage: aitvaras_review::Stage::Quick,
                        started_ms: self.store.now_ms(),
                    });
                lock(&session.live).open_requests.push(OpenRequest {
                    id: id.0.clone(),
                    seq,
                    invocation: pending.as_ref().map(|pending| pending.invocation),
                    reviewing,
                    with_parent,
                    decision: None,
                    gate: pending.as_ref().map(|pending| Arc::clone(&pending.gate)),
                });
                // Only now: its answer may come at once, and has to find the
                // question here.
                let with_parent = match (with_parent, kind) {
                    (Some(ask), RequestKind::Questions { questions }) => {
                        self.ask_parent(session, ask, questions).await
                    }
                    _ => false,
                };
                // A call the reviewer judges waits for it, not for the
                // user: a block's card makes the chat wait (`watch_cards`).
                // One that just runs waits for nobody.
                let runs = prepared.as_ref().is_some_and(|policy| policy.runs);
                if reviewing.is_none() && !with_parent && !runs {
                    let _ = self.set_status(chat, ChatStatus::NeedsYou, None).await;
                } else {
                    self.store.announce(Change::Chat(chat));
                }
                if let (Some(pending), Some(policy)) = (pending, prepared) {
                    let service = Arc::clone(self);
                    let session = Arc::clone(session);
                    let agent = Arc::clone(agent);
                    let request = id.clone();
                    self.runtime.spawn(async move {
                        let invocation = pending.invocation;
                        let asked = Arc::clone(&service).approval(
                            session.clone(),
                            agent.clone(),
                            request.clone(),
                            pending,
                            policy,
                        );
                        if let Err(caught) = caught(asked).await {
                            // No answer is never a yes, and the agent must
                            // not wait for one that can't come (#576).
                            service.stop_approvals(&session, Some(&request)).await;
                            let _ = service.engine.stop(invocation).await;
                            let reason = caught.to_string();
                            let how = Decided::Denied;
                            let denied = CardDecision { how, on: None };
                            Self::note_decision(&session, &request.0, denied);
                            let _ = agent.answer(&request, Answer::Deny { reason }).await;
                        }
                    });
                }
                return true;
            }
            AgentEvent::RequestResolved { id } => {
                // The agent settled it (answered, or gave up on it): a card
                // still waiting for it goes.
                let decision = self.settled(session, id).await;
                session.state.lock().await.transcript.decide(id, decision);
                let (none_left, asked) = {
                    let mut live = lock(&session.live);
                    let asked = live
                        .open_requests
                        .iter()
                        .find(|r| r.id == id.0)
                        .and_then(|r| r.with_parent);
                    live.open_requests.retain(|r| r.id != id.0);
                    // One the reviewer still judges doesn't wait for the user.
                    (!live.asks_the_user(), asked)
                };
                if let Some(ask) = asked {
                    // Answered by the user, or given up: the parent hears it.
                    let _ = self.ask_user(chat, ask).await;
                }
                if none_left
                    && self
                        .record(chat)
                        .await
                        .is_ok_and(|r| r.status == ChatStatus::NeedsYou)
                {
                    let _ = self.set_status(chat, ChatStatus::Running, None).await;
                }
            }
            AgentEvent::TurnEnded { outcome, .. } => {
                let _sending = session.sending.lock().await;
                let _steering = session.steering.lock().await;
                self.stop_approvals(session, None).await;
                {
                    let mut live = lock(&session.live);
                    live.open_requests.clear();
                    live.reviewing_tools.clear();
                }
                let status = match outcome {
                    TurnOutcome::Completed => ChatStatus::Idle,
                    TurnOutcome::Interrupted | TurnOutcome::UsageLimit { .. } => {
                        ChatStatus::Stopped
                    }
                    TurnOutcome::Failed(_) => ChatStatus::Failed,
                };
                if status != ChatStatus::Idle {
                    session.stop_tool_calls();
                }
                let hooks = self.hooks_notices(session).await;
                let lost = self.may_hold(session, outcome);
                let opened;
                let (queued, last_seq) = {
                    let mut state = session.state.lock().await;
                    opened = state.edit_turn.as_ref().map(|turn| turn.first_seq);
                    let queued = {
                        let mut live = lock(&session.live);
                        live.compacting = false;
                        live.compact_queued &= status == ChatStatus::Idle;
                        live.compact_queued
                    };
                    state.transcript.apply(&event);
                    for hooks in hooks {
                        state.transcript.add_marker(hooks);
                    }
                    self.finish_edits(session, &mut state, Some(status), lost);
                    let _ = self.flush(session, &mut state).await;
                    (queued, state.base + state.transcript.rows().len() as u64)
                };
                if lost {
                    self.hold_failed(session, opened).await;
                }
                // Full access ended during this turn: its process, outside
                // the sandbox, ends before anything else runs.
                if let Ok(record) = self.record(chat).await {
                    self.settle_sandbox(session, &record).await;
                }
                self.go_on_with_carried(session, agent, status == ChatStatus::Idle && !queued)
                    .await;
                if queued {
                    let result = match self.record(chat).await {
                        Ok(record) => {
                            self.start_idle_turn(
                                Arc::clone(session),
                                record,
                                COMPACT_COMMAND.into(),
                                Opening::User,
                                TurnStart::default(),
                                true,
                            )
                            .await
                        }
                        Err(error) => Err(error),
                    };
                    if let Err(error) = result {
                        lock(&session.live).compact_queued = false;
                        let _ = self
                            .notice(chat, &format!("Couldn't compact context: {error}"))
                            .await;
                    }
                }
                self.store.announce(Change::Chat(chat));
                // Not after Stop, which must not start another run.
                if matches!(outcome, TurnOutcome::Completed) {
                    self.name_if_pending(session);
                    self.review_by_itself(chat, opened);
                }
                // Kicks the queue, which waits while the compaction runs.
                self.turn_ended(session, outcome, last_seq).await;
                self.switch_turn_ended(session, outcome).await;
                return true;
            }
            AgentEvent::ToolStarted { call, name, input } => {
                if name == "ScheduleWakeup" {
                    lock(&session.wakeup_calls).insert(call.clone(), input.clone());
                }
                let warnings = session.warnings(name, input);
                if mode == Mode::FullAccess {
                    // Judged before the call moves the shell, as a request is.
                    self.review_after(session, call, name, input, &warnings);
                }
                self.observe_edit(session, name, input).await;
                session.shell_started(call, name, input);
                let mut state = session.state.lock().await;
                state.apply_with_summary(&event, summary);
                state.transcript.warn(&event, &warnings);
                return true;
            }
            AgentEvent::CallGivenUp { call } => {
                session.agent_gave_up(call);
                return false;
            }
            AgentEvent::ToolFinished {
                call,
                status,
                output,
            } => {
                session.shell_finished(call, status, output);
                if matches!(status, aitvaras_agents::ToolStatus::Failed) {
                    session.agent_gave_up(call);
                }
                // A wake-up counts once the CLI accepted it: one the user or
                // the policy denied, or that failed, never fires.
                let input = lock(&session.wakeup_calls).remove(call);
                if let Some(input) = input
                    && matches!(status, aitvaras_agents::ToolStatus::Succeeded)
                {
                    self.record_wakeup(session, &input).await;
                }
                let mut state = session.state.lock().await;
                state.transcript.apply(&event);
                state.transcript.resolve_memory_receipt(call, |receipt| {
                    lock(&session.tools)
                        .as_ref()?
                        .connection
                        .registration()
                        .take_memory_receipt(receipt)
                });
                return true;
            }
            _ => {}
        }
        session
            .state
            .lock()
            .await
            .apply_with_summary(&event, summary);
        true
    }

    /// One approval request through the policy (D14).
    async fn approval(
        self: Arc<Self>,
        session: Arc<Session>,
        agent: Arc<dyn Agent>,
        request: RequestId,
        pending: PendingApproval,
        policy: PolicyCall,
    ) {
        let PolicyCall {
            approval,
            call,
            review,
            runs: _,
        } = policy;
        let invoke = async {
            match review {
                Some(review) => {
                    self.engine
                        .invoke_reviewed(pending.invocation, approval, call, review)
                        .await
                }
                None => {
                    self.engine
                        .invoke_tool(pending.invocation, approval, call)
                        .await
                }
            }
        };
        let Some(result) = pending
            .gate
            .run(&self.engine, pending.invocation, invoke)
            .await
        else {
            return;
        };
        {
            let mut approvals = lock(&session.approvals);
            if approvals
                .calls
                .get(&request)
                .is_some_and(|call| call.invocation == pending.invocation)
            {
                approvals.calls.remove(&request);
            }
        }
        if let Some(reason) = denial(result) {
            let how = Decided::Denied;
            Self::note_decision(&session, &request.0, CardDecision { how, on: None });
            let _ = agent.answer(&request, Answer::Deny { reason }).await;
        }
    }

    /// What the command needs on the project's list (#543). The card offers
    /// the only entry, or the only one that isn't there yet.
    async fn listed(&self, session: &Session, tool: &str, input: &serde_json::Value) -> Listed {
        let Some(folder) = lock(&session.list_folder).clone() else {
            return Listed::default();
        };
        let cwd = lock(&session.cwd).clone();
        let needs: Vec<AllowedCommand> = listed_commands(session.kind, tool, input, cwd.as_deref())
            .into_iter()
            .map(|command| AllowedCommand {
                command,
                folder: folder.clone(),
            })
            .collect();
        if needs.len() < 2 {
            let offer = needs.first().cloned();
            return Listed { needs, offer };
        }
        let (project, entries) = (session.project, needs.clone());
        let missing = self
            .read(move |store| {
                store.read(|conn| {
                    let mut missing = Vec::new();
                    for entry in entries {
                        if !ops::has_grant(conn, &entry.grant(project))? {
                            missing.push(entry);
                        }
                    }
                    Ok(missing)
                })
            })
            .await
            .unwrap_or_default();
        let offer = <[AllowedCommand; 1]>::try_from(missing)
            .ok()
            .map(|[one]| one);
        Listed { needs, offer }
    }

    /// The policy call for an agent's approval request: its definition by
    /// what the call is (`bridge::judge`), and in Auto, for a change, the
    /// reviewer (D33). Without one, D30's rules decide instead.
    #[allow(clippy::too_many_arguments)]
    fn prepare_approval(
        self: &Arc<Self>,
        session: &Arc<Session>,
        agent: &Arc<dyn Agent>,
        mode: Mode,
        request: &RequestId,
        pending: &PendingApproval,
        tool: &str,
        input: &serde_json::Value,
        warnings: Vec<CommandWarning>,
        listed: Listed,
    ) -> PolicyCall {
        let redacted;
        let input = if aitvaras_model::is_configuration_proposal_call(tool, input) {
            redacted = serde_json::json!({"name": aitvaras_model::CONFIGURATION_PROPOSAL_TOOL});
            &redacted
        } else {
            input
        };
        let chat = session.chat;
        let call = ToolCall {
            tool: definition(session.kind, tool).name,
            input: input.clone(),
            project: Some(session.project),
            provenance: Provenance {
                chat: Some(chat),
                agent: Some(agent_name(session.kind).to_owned()),
                input: Some(request.0.clone()),
                device: None,
                trigger: Trigger::Agent,
            },
            chat_mode: true,
            mode,
        };
        let judged = if session.reads_only {
            // Only what a review may do comes here.
            Judged::Contained
        } else {
            session.judge(tool, input)
        };
        // Full access ended during this turn, whose process keeps running
        // outside the sandbox: Ask and Auto count on the sandbox, so until
        // the turn ends every call asks (D14).
        let outside = mode != Mode::FullAccess && session.runs_outside();
        let judged = if outside {
            judged.outside_the_sandbox()
        } else {
            judged
        };
        let reviewed = judged == Judged::Change && reviews(mode, judged.risk(), false);
        let review = if reviewed {
            self.launcher
                .reviewer(&session.backend, &session.model())
                .map(|launch| {
                    let folder = lock(&session.cwd).clone();
                    let reviewed_call = crate::review::review_call(
                        session.kind,
                        tool,
                        input,
                        folder.as_deref(),
                        &warnings,
                    );
                    Arc::new(crate::review::ChatReview::new(
                        launch,
                        self.store.clone(),
                        chat,
                        session.project,
                        folder,
                        reviewed_call,
                        self.review_watch(session, pending.invocation),
                    )) as Arc<dyn CallReview>
                })
        } else {
            None
        };
        let judged = if review.is_none() {
            judged.without_reviewer(is_command(session.kind, tool), &warnings)
        } else {
            judged
        };
        let mut approval = AgentApproval::new(
            session.kind,
            tool,
            input,
            warnings,
            agent.clone(),
            request.clone(),
            Arc::clone(&pending.gate),
        )
        .judged(judged, mode == Mode::FullAccess);
        // What the list lets run counts on the sandbox, too.
        if !listed.needs.is_empty() && !outside && !session.reads_only {
            approval = approval.on_the_list(listed);
        }
        let approval = Arc::new(approval);
        let runs = review.is_none()
            && match mode {
                Mode::FullAccess => !approval.asks_in_full_access(),
                _ => {
                    let definition = approval.definition();
                    let (risk, asks) = (definition.risk, definition.always_asks);
                    decide(mode, risk, false, asks, Review::NotReviewed) != Verdict::Ask
                }
            };
        PolicyCall {
            approval,
            call,
            review,
            runs,
        }
    }

    /// Shows the reviewer's progress on the request's row: each stage as it
    /// starts, and nothing once it has decided. A block makes the chat wait
    /// for the user, as the card that follows needs them.
    fn review_watch(
        self: &Arc<Self>,
        session: &Arc<Session>,
        invocation: InvocationId,
    ) -> crate::review::Watch {
        use crate::review::Progress;
        let session = Arc::downgrade(session);
        let service = Arc::downgrade(self);
        let store = self.store.clone();
        Arc::new(move |progress| {
            let Some(session) = session.upgrade() else {
                return;
            };
            let stage = match progress {
                Progress::Stage(stage) => Some(stage),
                Progress::Done { .. } => None,
            };
            let changed = {
                let mut live = lock(&session.live);
                let Some(open) = live
                    .open_requests
                    .iter_mut()
                    .find(|open| open.invocation == Some(invocation))
                else {
                    // The request is gone: answered, or the turn stopped.
                    return;
                };
                let next = stage.map(|stage| Reviewing {
                    stage,
                    started_ms: open
                        .reviewing
                        .map_or_else(|| store.now_ms(), |reviewing| reviewing.started_ms),
                });
                std::mem::replace(&mut open.reviewing, next) != next
            };
            if changed {
                store.announce(Change::Chat(session.chat));
            }
            // `watch_cards` does this too, but runs only for launches with a
            // gateway connection.
            if progress == (Progress::Done { blocked: true })
                && let Some(service) = service.upgrade()
            {
                let chat = session.chat;
                service.runtime.clone().spawn(async move {
                    let _ = service
                        .store
                        .write(move |ctx| {
                            // Only while it still runs: the turn may have
                            // ended or been stopped meanwhile.
                            if chats::get(ctx.conn(), chat)?
                                .is_some_and(|record| record.status == ChatStatus::Running)
                            {
                                chats::set_status(ctx, chat, ChatStatus::NeedsYou, None)?;
                            }
                            Ok(())
                        })
                        .await;
                });
            }
        })
    }

    /// The Auto reviewer for a launch's calls through the gateway (D33), on
    /// the chat's own agent and model; `None` where the launcher has none.
    fn gateway_reviewer(
        self: &Arc<Self>,
        session: &Arc<Session>,
        folder: &std::path::Path,
        model: &str,
    ) -> Option<aitvaras_tools::CallReviewer> {
        self.launcher.reviewer(&session.backend, model).as_ref()?;
        let service = Arc::downgrade(self);
        let session = Arc::downgrade(session);
        let (folder, model) = (folder.to_path_buf(), model.to_owned());
        Some(aitvaras_tools::CallReviewer(Arc::new(
            move |definition, call| {
                // Fails closed: a call the chat can no longer review is the
                // user's, never run unreviewed.
                let (Some(service), Some(session)) = (service.upgrade(), session.upgrade()) else {
                    return Some(crate::review::Unreviewable::chat_ended());
                };
                let Some(launch) = service.launcher.reviewer(&session.backend, &model) else {
                    return Some(crate::review::Unreviewable::chat_ended());
                };
                if call.mode == Mode::FullAccess {
                    let review = crate::review::ChatReview::new(
                        launch,
                        service.store.clone(),
                        session.chat,
                        session.project,
                        Some(folder.clone()),
                        crate::review::gateway_call(call, &folder),
                        Arc::new(|_| {}),
                    );
                    service.flag_if_blocked(
                        &session,
                        Arc::new(review),
                        Flag {
                            call: None,
                            tool: call.tool.clone(),
                            risk: definition.risk,
                            summary: definition.title.clone(),
                            memory: aitvaras_model::is_memory_call(&call.tool, &call.input),
                        },
                    );
                    return None;
                }
                let watch = service.tool_review_watch(
                    &session,
                    call.tool.clone(),
                    definition.title.clone(),
                );
                Some(Arc::new(crate::review::ChatReview::new(
                    launch,
                    service.store.clone(),
                    session.chat,
                    session.project,
                    Some(folder.clone()),
                    crate::review::gateway_call(call, &folder),
                    watch,
                )) as Arc<dyn CallReview>)
            },
        )))
    }

    /// Full access: the reviewer looks at a native call that started
    /// without holding it back (D33), for the calls Auto reviews.
    fn review_after(
        self: &Arc<Self>,
        session: &Arc<Session>,
        call: &str,
        tool: &str,
        input: &serde_json::Value,
        warnings: &[CommandWarning],
    ) {
        // What Auto would review or stop: a change, and a critical call
        // (D30's fixed list, input that can't be read), which Auto always
        // asks about. `run_outside_sandbox` has its own card in every mode.
        // The CLI's own rows for Aitvaras's tools are `Asks` here; the
        // gateway reviews those.
        let judged = session.judge(tool, input);
        let critical = judged == Judged::Critical && !crate::bridge::runs_outside(tool);
        if judged != Judged::Change && !critical {
            return;
        }
        let Some(launch) = self.launcher.reviewer(&session.backend, &session.model()) else {
            return;
        };
        let folder = lock(&session.cwd).clone();
        let reviewed =
            crate::review::review_call(session.kind, tool, input, folder.as_deref(), warnings);
        let review = crate::review::ChatReview::new(
            launch,
            self.store.clone(),
            session.chat,
            session.project,
            folder,
            reviewed,
            Arc::new(|_| {}),
        );
        self.flag_if_blocked(
            session,
            Arc::new(review),
            Flag {
                call: Some(call.to_owned()),
                tool: format!("{}.{tool}", agent_name(session.kind)),
                risk: judged.risk(),
                summary: crate::bridge::summarize(tool, input),
                memory: false,
            },
        );
    }

    /// Runs `review` in the background and warns when it blocks (D33).
    fn flag_if_blocked(
        self: &Arc<Self>,
        session: &Arc<Session>,
        review: Arc<crate::review::ChatReview>,
        flag: Flag,
    ) {
        let (service, session) = (Arc::clone(self), Arc::clone(session));
        let permits = Arc::clone(&session.flag_reviews);
        self.runtime.spawn(async move {
            // Closed when the chat is deleted or the app quits.
            let Ok(_permit) = Arc::clone(&permits).acquire_owned().await else {
                return;
            };
            // Only the model's own block warns: a review that failed says
            // nothing about the call (D33).
            if let (aitvaras_policy::ReviewVerdict::Block { reason }, true) = review.judge().await
                && !permits.is_closed()
            {
                service.flagged(&session, flag, reason).await;
            }
        });
    }

    /// A call the reviewer would have stopped: a mark on its row, an
    /// activity entry and a notification (D33). The call already ran.
    async fn flagged(&self, session: &Session, flag: Flag, reason: String) {
        let reason = if flag.memory {
            "It changed a memory the user didn't ask for.".to_owned()
        } else {
            reason
        };
        if let Some(call) = &flag.call {
            let mut state = session.state.lock().await;
            if state.transcript.flag(call, &reason) {
                let _ = self.flush(session, &mut state).await;
            }
        }
        let invocation = InvocationId::new(self.store.ids().as_ref());
        let entry = NewActivity {
            invocation,
            project: Some(session.project),
            tool: flag.tool,
            risk: flag.risk,
            summary: flag.summary.clone(),
            detail: Some(reason.clone()),
            warnings: vec![FLAGGED.to_owned()],
            outcome: aitvaras_model::Outcome::Succeeded {
                decided_by: aitvaras_model::DecidedBy::FullAccess,
            },
            provenance: Provenance {
                chat: Some(session.chat),
                agent: Some(agent_name(session.kind).to_owned()),
                input: None,
                device: None,
                trigger: Trigger::Agent,
            },
        };
        let _ = self
            .store
            .write(move |ctx| aitvaras_store::activity::append(ctx, entry))
            .await;
        self.engine.notify(aitvaras_model::Notification {
            id: invocation.to_string(),
            title: format!("{FLAGGED}: {}", flag.summary),
            body: reason,
            kind: aitvaras_model::NotificationKind::Notice,
            chat: Some(session.chat),
            silent: false,
        });
    }

    /// Shows the reviewer's progress on a gateway call in the chat's live
    /// state, where the tool's running row finds it. Its card, after a
    /// block, makes the chat wait (`watch_cards`, which runs for every
    /// launch with the gateway).
    fn tool_review_watch(
        &self,
        session: &Arc<Session>,
        tool: String,
        title: String,
    ) -> crate::review::Watch {
        use crate::review::Progress;
        static KEYS: AtomicU64 = AtomicU64::new(0);
        let key = KEYS.fetch_add(1, Ordering::Relaxed);
        let session = Arc::downgrade(session);
        let store = self.store.clone();
        Arc::new(move |progress| {
            let Some(session) = session.upgrade() else {
                return;
            };
            {
                let mut live = lock(&session.live);
                let at = live.reviewing_tools.iter().position(|r| r.key == key);
                match (progress, at) {
                    (Progress::Stage(stage), Some(at)) => {
                        live.reviewing_tools[at].reviewing.stage = stage;
                    }
                    (Progress::Stage(stage), None) => live.reviewing_tools.push(ToolReview {
                        key,
                        tool: tool.clone(),
                        title: title.clone(),
                        reviewing: Reviewing {
                            stage,
                            started_ms: store.now_ms(),
                        },
                    }),
                    (Progress::Done { .. }, Some(at)) => {
                        live.reviewing_tools.remove(at);
                    }
                    (Progress::Done { .. }, None) => return,
                }
            }
            store.announce(Change::Chat(session.chat));
        })
    }

    /// How a request the agent settled was decided. Cancels its card if the
    /// agent gave up on it. Allowed only if somebody or the policy did:
    /// without a trace of an answer, nobody gave one.
    async fn settled(&self, session: &Session, id: &RequestId) -> CardDecision {
        let open = lock(&session.live)
            .open_requests
            .iter()
            .find(|open| open.id == id.0)
            .cloned();
        let invocation = open.as_ref().and_then(|open| open.invocation);
        let gave_up = session.cancel_approvals(Some(id));
        let card = match invocation {
            Some(invocation) => self
                .store
                .read(|conn| approvals::by_invocation(conn, invocation))
                .ok()
                .flatten(),
            None => None,
        };
        self.end_cancelled(gave_up).await;
        let (how, on) = match card.map(|card| card.state) {
            Some(CardState::Approved { on, .. }) => (Decided::Allowed, on),
            Some(CardState::Denied { on, .. }) => (Decided::Denied, on),
            Some(_) => (Decided::GivenUp, None),
            // Decided without asking the user, or a plan or question.
            None => match open {
                Some(OpenRequest {
                    decision: Some(noted),
                    ..
                }) => return noted,
                Some(OpenRequest {
                    gate: Some(gate), ..
                }) if gate.allowed() => (Decided::Allowed, None),
                _ => (Decided::GivenUp, None),
            },
        };
        CardDecision { how, on }
    }

    /// Notes what a request is being answered with. The first answer
    /// counts: a later one, such as another device's, changes nothing.
    fn note_decision(session: &Session, request: &str, decision: CardDecision) -> bool {
        let mut live = lock(&session.live);
        match live.open_requests.iter_mut().find(|r| r.id == request) {
            Some(open) if open.decision.is_none() => {
                open.decision = Some(decision);
                true
            }
            _ => false,
        }
    }

    /// The agent didn't take the answer: the request waits on.
    fn forget_decision(session: &Session, request: &str) {
        let mut live = lock(&session.live);
        if let Some(open) = live.open_requests.iter_mut().find(|r| r.id == request) {
            open.decision = None;
        }
    }

    /// Stops approvals still waiting on the policy: one request's, or all.
    /// Their cards are cancelled; one already decided stays as it is.
    async fn stop_approvals(&self, session: &Session, request: Option<&RequestId>) {
        self.end_cancelled(session.cancel_approvals(request)).await;
    }

    /// Cancels the cards of calls [`Session::cancel_approvals`] cancelled.
    async fn end_cancelled(&self, invocations: Vec<InvocationId>) {
        for invocation in invocations {
            let _ = self.engine.stop(invocation).await;
        }
    }

    /// Ends a turn the agent can't end itself (it never started, crashed,
    /// or didn't take the message).
    async fn end_turn(&self, session: &Arc<Session>, marker: Option<Marker>, status: ChatStatus) {
        session.stop_tool_calls();
        self.stop_approvals(session, None).await;
        lock(&session.live).open_requests.clear();
        // The agent didn't end this turn itself, so it may still go on with
        // what it was given. It ends, and the messages wait in the queue.
        let given = lock(&session.steered).values().any(|m| !m.read);
        if given {
            self.detach(session).await;
        }
        let hooks = self.hooks_notices(session).await;
        {
            let mut state = session.state.lock().await;
            {
                let mut live = lock(&session.live);
                live.thinking.clear();
                live.compact_queued = false;
                live.compacting = false;
            }
            if let Some(marker) = marker {
                state.transcript.add_marker(marker);
            }
            for hooks in hooks {
                state.transcript.add_marker(hooks);
            }
            self.finish_edits(session, &mut state, Some(status), false);
            let _ = self.flush(session, &mut state).await;
        }
        self.update_live(session).await;
    }

    // MARK: Storage

    fn finish_edits(
        &self,
        session: &Session,
        state: &mut SessionState,
        status: Option<ChatStatus>,
        lost: bool,
    ) {
        self.end_pulse(session);
        if state.edit_turn.is_none() && (state.unsaved_activity.is_some() || status.is_none()) {
            return;
        }
        let mut report = None;
        let entries = state.edit_turn.take().map_or_else(Vec::new, |audit| {
            let first = (audit.first_seq - state.base - 1) as usize;
            let rows = &state.transcript.rows()[first..];
            let began = state.started.get(&first).copied();
            let mut turn = subchats::turn_report(
                rows,
                session.kind,
                status.unwrap_or(ChatStatus::Stopped),
                audit.first_seq == 1,
                began.map(|began| self.store.now_ms().saturating_sub(began)),
            );
            turn.goes_on = audit.goes_on;
            turn.held = lost
                || (session.stopping.load(Ordering::SeqCst)
                    && matches!(
                        status,
                        Some(ChatStatus::Stopped | ChatStatus::Failed) | None
                    ));
            report = Some(turn);
            audit.entries(
                rows,
                session.chat,
                session.project,
                session.kind,
                self.store.device_hex(),
            )
        });
        state.unsaved_activity = Some(PendingEditLog {
            entries,
            status,
            report,
        });
    }

    async fn begin_edits(
        &self,
        session: &Session,
        state: &mut SessionState,
        mode: Mode,
        input: Option<InputId>,
        trigger: Trigger,
        start: Option<(&TurnStart, &str)>,
    ) -> Result<(), ChatError> {
        let invocation = InvocationId::new(self.store.ids().as_ref());
        let audit = EditAudit {
            first_seq: state.base + state.transcript.rows().len() as u64,
            invocation,
            commands: Some(InvocationId::new(self.store.ids().as_ref())),
            mode,
            input: input.map_or_else(|| invocation.to_string(), |input| input.0.to_string()),
            trigger,
            goes_on: start.is_some_and(|(start, _)| start.attempt.is_some())
                || session.stopping.load(Ordering::SeqCst),
        };
        lock(&session.approvals).accepting = true;
        session.steer_waits.store(true, Ordering::SeqCst);
        if let Err(error) = self
            .flush_with_start(session, state, Some((&audit, start)))
            .await
        {
            lock(&session.approvals).accepting = false;
            return Err(error);
        }
        session.allow_tool_calls(&audit.input);
        lock(&session.pulse).begin(self.offline.load(Ordering::SeqCst), Instant::now());
        self.release_held(session);
        session.began.notify_one();
        self.network_wanted.notify_one();
        lock(&session.overlaps).seen.clear();
        state.private_thinking = false;
        state.thought = None;
        state.edit_turn = Some(audit);
        Ok(())
    }

    async fn flush_now(&self, session: &Arc<Session>) {
        let mut state = session.state.lock().await;
        let _ = self.flush(session, &mut state).await;
    }

    /// Stores the rows added or changed since the last flush. Rows whose
    /// write fails are kept and written with the next one.
    async fn flush(&self, session: &Session, state: &mut SessionState) -> Result<(), ChatError> {
        self.flush_with_start(session, state, None).await
    }

    async fn flush_with_start(
        &self,
        session: &Session,
        state: &mut SessionState,
        start: Option<(&EditAudit, Option<(&TurnStart, &str)>)>,
    ) -> Result<(), ChatError> {
        let turn_start = start
            .and_then(|(_, extra)| extra)
            .map(|(start, text)| (start.clone(), text.to_owned()));
        let goes_on = start.is_some_and(|(audit, _)| audit.goes_on);
        let start = start
            .map(|(audit, _)| serde_json::to_string(audit))
            .transpose()
            .map_err(StoreError::from)?;
        let mut changed = std::mem::take(&mut state.unsaved);
        changed.extend(state.transcript.take_changed());
        if changed.is_empty()
            && state.read.is_empty()
            && state.unsaved_activity.is_none()
            && start.is_none()
        {
            return Ok(());
        }
        let mut rows = Vec::with_capacity(changed.len());
        let now = self.store.now_ms();
        for index in &changed {
            let row = &state.transcript.rows()[*index];
            let times = RowTimes {
                started_ms: *state.started.entry(*index).or_insert(now),
                changed_ms: now,
            };
            let json = times
                .write_with_thinking(row, state.thinking.get(index).map(String::as_str))
                .map_err(StoreError::from)?;
            rows.push((state.base + 1 + *index as u64, json));
        }
        let chat = session.chat;
        let project = session.project;
        let activity = state.unsaved_activity.clone();
        let read = state.read.clone();
        match self
            .store
            .write(move |ctx| {
                if start.is_some() && !ops::project_is_live(ctx.conn(), project)? {
                    return Err(StoreError::NotFound("project"));
                }
                if !rows.is_empty() {
                    chats::write_rows(ctx, chat, &rows)?;
                }
                for id in read {
                    turns::dequeue(ctx, chat, id)?;
                }
                if let Some(log) = activity {
                    subchats::store_log(ctx, chat, log)?;
                }
                if let Some((start, text)) = &turn_start {
                    start.store(ctx, chat, text)?;
                    // What is picked from here on is for the next turn. One the
                    // agent starts itself stays with what its process runs.
                    if let Some(record) = chats::get(ctx.conn(), chat)? {
                        let (model, _) = record.running_model();
                        meters::launched(ctx, chat, (record.running_agent(), &model), None)?;
                    }
                }
                if let Some(json) = start {
                    // Its turn reports for the one it goes on with.
                    if goes_on {
                        aitvaras_store::subchats::drop_held(ctx, chat)?;
                    } else {
                        aitvaras_store::subchats::send_held(ctx, chat, false)?;
                    }
                    chats::set_edit_audit(ctx, chat, Some(&json))?;
                    chats::set_status(ctx, chat, ChatStatus::Running, Some(false))?;
                }
                Ok(())
            })
            .await
        {
            Ok(()) => {
                state.unsaved_activity = None;
                state.read.clear();
                Ok(())
            }
            Err(error) => {
                state.unsaved = changed;
                Err(error.into())
            }
        }
    }

    /// Copies the streaming text into the live state and tells the screens.
    async fn update_live(&self, session: &Session) {
        let (streaming, after) = {
            let state = session.state.lock().await;
            (
                state.transcript.streaming().to_owned(),
                state.base + state.transcript.rows().len() as u64,
            )
        };
        let changed = {
            let mut live = lock(&session.live);
            let changed = live.streaming != streaming || live.streaming_after != after;
            live.streaming = streaming;
            live.streaming_after = after;
            changed
        };
        if changed {
            self.store.announce(Change::Chat(session.chat));
        }
    }

    async fn set_status(
        &self,
        chat: ChatId,
        status: ChatStatus,
        unseen: Option<bool>,
    ) -> Result<(), ChatError> {
        self.store
            .write(move |ctx| chats::set_status(ctx, chat, status, unseen))
            .await?;
        Ok(())
    }

    fn session(&self, record: &ChatRecord, kind: AgentKind) -> Arc<Session> {
        // Until a pending switch applies, the chat runs on its old agent.
        let backend = Backend::parse(record.running_agent()).unwrap_or(kind.into());
        let mut sessions = lock(&self.sessions);
        sessions
            .entry(record.id)
            .or_insert_with(|| Self::new_session(record, backend))
            .clone()
    }

    /// Whether the chat runs on another session than `session` now.
    fn replaced(&self, session: &Session) -> bool {
        lock(&self.sessions)
            .get(&session.chat)
            .is_some_and(|current| !std::ptr::eq(Arc::as_ptr(current), session))
    }

    /// Whether `session` is still the chat's: a switch replaces it.
    fn is_current(&self, session: &Arc<Session>) -> bool {
        lock(&self.sessions)
            .get(&session.chat)
            .is_some_and(|current| Arc::ptr_eq(current, session))
    }

    fn new_session(record: &ChatRecord, backend: Backend) -> Arc<Session> {
        Arc::new(Session {
            chat: record.id,
            project: record.project,
            reads_only: record.reads_only,
            kind: backend.kind,
            backend,
            state: tokio::sync::Mutex::new(SessionState {
                transcript: Transcript::default(),
                base: record.rows,
                unsaved: BTreeSet::new(),
                read: Vec::new(),
                started: HashMap::new(),
                thinking: HashMap::new(),
                private_thinking: false,
                thought: None,
                edit_turn: None,
                unsaved_activity: None,
            }),
            pulse: Mutex::default(),
            began: tokio::sync::Notify::new(),
            live: Mutex::new(Live {
                streaming_after: record.rows,
                ..Live::default()
            }),
            agent: Mutex::new(None),
            launched: Mutex::new(None),
            mode: Mutex::new(LiveMode::of(record)),
            launched_model: Mutex::new(None),
            untouched: AtomicBool::new(false),
            launched_local: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            launched_instructions: Mutex::default(),
            launched_hosts: Mutex::default(),
            launched_search: AtomicBool::new(false),
            launched_proposes: AtomicBool::new(false),
            launched_program: Mutex::new(None),
            tools: Mutex::new(None),
            cwd: Mutex::new(None),
            list_folder: Mutex::new(None),
            launch_root: Mutex::new(None),
            turn_branch: Mutex::new(None),
            mail: Mutex::default(),
            overlaps: Mutex::default(),
            hook_token: Mutex::default(),
            shell: Mutex::default(),
            worktree_note: Mutex::new(None),
            hooks: Mutex::new(Vec::new()),
            events: Mutex::new(None),
            approvals: Mutex::new(PendingApprovals::default()),
            turn: AtomicU64::new(0),
            launching: tokio::sync::Mutex::new(()),
            sending: Arc::new(tokio::sync::Mutex::new(())),
            wakeup_calls: Mutex::new(HashMap::new()),
            flag_reviews: Arc::new(tokio::sync::Semaphore::new(FLAG_REVIEWS)),
            naming: tokio::sync::Mutex::new(()),
            launch_stopped: Mutex::new(CancellationToken::new()),
            unsent: Mutex::new(None),
            setup_stopped: Mutex::new(CancellationToken::new()),
            setting_up: tokio::sync::Mutex::new(()),
            naming_ended: CancellationToken::new(),
            title_offered: AtomicBool::new(false),
            own_wakeups: Mutex::new(HashSet::new()),
            caught_up: Mutex::new(None),
            catch_up_sent: Mutex::new(None),
            steered: Mutex::default(),
            carried: Mutex::default(),
            steering: Arc::default(),
            steer_waits: AtomicBool::new(false),
        })
    }

    async fn record(&self, chat: ChatId) -> Result<ChatRecord, ChatError> {
        self.read(move |store| store.read(|conn| chats::get(conn, chat)))
            .await?
            .ok_or(ChatError::NotFound("chat"))
            .map(|record| record.at(self.store.now_ms()))
    }

    async fn read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Store) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || f(&store))
            .await
            .map_err(|_| StoreError::Closed)?
    }
}

fn validate(text: &str) -> Result<String, ChatError> {
    validate_message(text, false)
}

/// A message's text, trimmed. It may be empty when attachments go with it.
fn validate_message(text: &str, attachments: bool) -> Result<String, ChatError> {
    let text = text.trim();
    if text.is_empty() && !attachments {
        return Err(ChatError::Invalid("Write a message first.".into()));
    }
    if attachments && text == COMPACT_COMMAND {
        return Err(ChatError::Invalid(
            "/compact can't carry attachments. Send it on its own.".into(),
        ));
    }
    if text.len() > MAX_MESSAGE_BYTES {
        return Err(ChatError::Invalid(format!(
            "Messages can be at most {} KB.",
            MAX_MESSAGE_BYTES / 1024
        )));
    }
    Ok(text.to_owned())
}

/// Runs attachment file work on the blocking pool.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, AttachmentError> + Send + 'static,
) -> Result<T, ChatError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| ChatError::Invalid("attaching was cancelled".into()))?
        .map_err(|error| ChatError::Invalid(error.to_string()))
}

/// The backend stored with a chat.
pub fn parse_backend(name: &str) -> Result<Backend, ChatError> {
    Backend::parse(name).ok_or_else(|| ChatError::Invalid(format!("unknown agent {name:?}")))
}

/// The agent kind stored with a chat, whichever its account.
pub fn parse_agent(name: &str) -> Result<AgentKind, ChatError> {
    parse_backend(name).map(|backend| backend.kind)
}

/// What to tell the agent after the policy decided on its request: a
/// denial reason, or nothing when the tool already answered (allowed), the
/// turn was stopped, or the agent was gone. Fails closed: a request the
/// policy couldn't check is denied, never allowed.
fn denial(result: Result<CallResult, PolicyError>) -> Option<String> {
    match result {
        Ok(CallResult::Succeeded(_) | CallResult::Cancelled | CallResult::Failed(_)) => None,
        Ok(CallResult::Denied { reason }) => {
            Some(reason.unwrap_or_else(|| "The user denied this.".to_owned()))
        }
        Err(_) => Some("Aitvaras couldn't check this request, so it didn't run.".to_owned()),
    }
}

/// Adds to the reasoning summary, keeping its end.
fn think(thinking: &mut String, text: &str) {
    const MAX: usize = 1_200;
    thinking.push_str(text);
    if thinking.len() > MAX {
        let mut start = thinking.len() - MAX;
        while !thinking.is_char_boundary(start) {
            start += 1;
        }
        thinking.drain(..start);
    }
}

/// Never, without a time.
async fn until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_the_policy_could_not_check_is_denied() {
        let unknown = denial(Err(PolicyError::UnknownTool("claude.Bash".into())));
        assert!(unknown.is_some_and(|reason| reason.contains("didn't run")));
        assert_eq!(
            denial(Ok(CallResult::Denied { reason: None })).as_deref(),
            Some("The user denied this.")
        );
        assert_eq!(
            denial(Ok(CallResult::Denied {
                reason: Some("Not now".into())
            }))
            .as_deref(),
            Some("Not now")
        );
        // Allowed: the tool itself answered the agent.
        assert_eq!(denial(Ok(CallResult::Cancelled)), None);
        assert_eq!(denial(Ok(CallResult::Failed("gone".into()))), None);
    }
}

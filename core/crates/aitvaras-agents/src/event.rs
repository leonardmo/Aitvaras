//! The normalized event stream every adapter produces.
//!
//! Events carry only what the transcript, the activity panel and the
//! composer need. Raw CLI frames never leave the adapter.

use aitvaras_model::UsageLimits;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Identifies one message the user sent. Chosen by the chat layer, so a
/// retry after an uncertain outcome can be matched to its original.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct InputId(pub Uuid);

/// A pending request from the agent (approval, plan, questions). Opaque: it
/// encodes the native correlation ID.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RequestId(pub String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

/// What started a turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOrigin {
    /// One or more user inputs.
    User,
    /// The agent started the turn itself. The transcript shows a compact
    /// marker instead of a user bubble.
    Autonomous(WakeReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeReason {
    Conversation,
    Wakeup,
    Scheduled,
    Monitor,
    BackgroundTask,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Succeeded,
    Failed,
    /// Denied by the user or the policy. The tool did not run, and the model
    /// saw the reason.
    Denied {
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    /// The key the answer is returned under.
    pub id: String,
    pub prompt: String,
    pub options: Vec<QuestionOption>,
    pub multiple: bool,
    pub free_text: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    /// A tool call that needs approval before it runs.
    Approval {
        tool: String,
        input: Value,
    },
    /// A plan to approve before the agent implements it.
    Plan {
        text: String,
    },
    Questions {
        questions: Vec<Question>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub text: String,
    pub status: StepStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactTrigger {
    Manual,
    Auto,
}

/// Token use. `context_tokens` / `context_window` drive the gauge.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub context_tokens: Option<u64>,
    pub context_window: Option<u64>,
    pub cost_usd: Option<f64>,
    /// How fast the model answered. Only for local models, which have no
    /// limits to show; `None` for an answer too short to tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_per_second: Option<u32>,
}

impl Usage {
    /// A complete, plausible sample from one report. Never fill in missing values.
    pub fn context(&self) -> Option<(u64, u64)> {
        let used = self.context_tokens?;
        let window = self.context_window?;
        (window > 0 && used <= window).then_some((used, window))
    }
}

/// Subscription usage window, as the CLI reports it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RateLimit {
    pub window: Option<String>,
    pub rejected: bool,
    /// Unix seconds.
    pub resets_at: Option<u64>,
    /// How much of each limit is used, where the CLI reports it.
    #[serde(default, skip_serializing_if = "UsageLimits::is_empty")]
    pub limits: UsageLimits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    SignedOut,
    Offline,
    Provider,
    /// The local model's server is away, or no longer has the model as the
    /// launch was given it.
    ModelServer,
    /// The CLI exited or the transport broke.
    Crashed,
    /// The CLI sent something the adapter couldn't use.
    Protocol,
    /// The CLI is signed in with an API key instead of a subscription login,
    /// which Aitvaras never uses silently (D13).
    ApiKey,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    Completed,
    Interrupted,
    UsageLimit {
        resets_at: Option<u64>,
        /// Which one, such as "Weekly limit", where the CLI said it. Plain
        /// text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<String>,
    },
    Failed(FailureKind),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandInfo {
    pub name: String,
    pub description: String,
    /// Path of the skill or command file, when the CLI reports one.
    pub path: Option<String>,
    pub skill: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerInfo {
    pub name: String,
    pub status: String,
    pub origin: crate::launch::McpOrigin,
}

/// What the CLI reports about itself at start: version, model, commands,
/// skills and the MCP servers it actually loaded. The reach view compares
/// the servers across accounts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupReport {
    pub cli_version: Option<String>,
    pub model: Option<String>,
    pub tools: Vec<String>,
    pub commands: Vec<CommandInfo>,
    pub mcp_servers: Vec<McpServerInfo>,
}

/// Why the CLI tries its request to the provider again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryCause {
    /// No connection.
    Network,
    /// The provider answered with an error.
    Provider,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "event")]
pub enum AgentEvent {
    /// The provider can't be reached or fails; the CLI goes on trying. The
    /// next event of another kind means it worked again.
    Retrying {
        cause: RetryCause,
    },
    /// The CLI shortens its context, which can take minutes without news.
    /// [`AgentEvent::Compacted`] ends it too.
    Compacting {
        running: bool,
    },
    /// The native session ID, needed to resume or fork later.
    SessionStarted {
        session: String,
    },
    Setup(SetupReport),
    TurnStarted {
        origin: TurnOrigin,
    },
    /// The provider acknowledged this input. A catch-up watermark advances
    /// only after this event.
    InputAccepted {
        input: InputId,
    },
    /// The turn that ends with the next event didn't get to these inputs
    /// ([`crate::Agent::steer`]): the CLI goes on with them by itself, in a
    /// turn of its own. Inputs that aren't named here are gone with the turn.
    InputsCarried {
        inputs: Vec<InputId>,
    },
    TextDelta {
        item: Option<String>,
        text: String,
    },
    ThinkingDelta {
        item: Option<String>,
        text: String,
    },
    /// A complete message. `input` binds a user message to the input that
    /// produced it; `commentary` marks progress text between tool calls.
    Message {
        item: String,
        role: Role,
        text: String,
        input: Option<InputId>,
        commentary: bool,
    },
    ToolStarted {
        call: String,
        name: String,
        input: Value,
    },
    /// Live output of a running command, for the inline terminal.
    ToolOutput {
        call: String,
        text: String,
    },
    ToolFinished {
        call: String,
        status: ToolStatus,
        output: Value,
    },
    /// The CLI no longer waits for a call that has no row to say so: one
    /// inside a subagent failed, or one in the background was stopped.
    CallGivenUp {
        call: String,
    },
    Request {
        id: RequestId,
        call: Option<String>,
        kind: RequestKind,
    },
    /// A request was answered or withdrawn by the CLI.
    RequestResolved {
        id: RequestId,
    },
    /// The step list.
    PlanUpdated {
        steps: Vec<PlanStep>,
    },
    /// A local command (`/usage`, `/context`) and its output. Rendered as the
    /// command with its output attached, never as raw markup.
    CommandOutput {
        input: Option<InputId>,
        command: String,
        output: String,
    },
    Compacted {
        trigger: CompactTrigger,
        tokens_before: Option<u64>,
    },
    Usage(Usage),
    /// UTF-8 bytes of Aitvaras-authored prompt text sent to the CLI.
    ContextAdded {
        bytes: u64,
    },
    RateLimit(RateLimit),
    TurnEnded {
        /// Every input this turn answered. Claude can answer queued inputs
        /// with one result.
        inputs: Vec<InputId>,
        outcome: TurnOutcome,
        /// The turn ended after a tool call without an answer. The chat shows
        /// "The agent stopped without answering" with Continue.
        without_answer: bool,
        /// Where a fork can branch after this turn (Claude: the last
        /// assistant message; Codex: the turn). Used for editing a later
        /// message in place.
        fork_point: Option<String>,
    },
    /// A turn opened for messages the last one left is over before it began:
    /// the CLI gave these back.
    TurnUnread {
        inputs: Vec<InputId>,
    },
    /// The CLI process ended. No more events follow.
    Exited {
        failure: Option<FailureKind>,
    },
}

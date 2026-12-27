use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::Serialize;
use serde_json::Value;

use crate::capability::CapabilityTable;
use crate::error::AgentError;
use crate::event::{AgentEvent, InputId, RequestId};
use crate::input::{CatchUp, TurnInput};

/// Defines [`AgentKind`] with the list of its kinds, so none is left out.
macro_rules! agent_kinds {
    ($($kind:ident),*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
        #[serde(rename_all = "snake_case")]
        pub enum AgentKind {
            $($kind),*
        }

        impl AgentKind {
            /// Every kind. What must hold for each of them, such as the
            /// homes a sandbox denies, goes through this list.
            pub const ALL: &'static [AgentKind] = &[$(AgentKind::$kind),*];
        }
    };
}

agent_kinds!(Claude, Codex, Pi);

impl AgentKind {
    pub fn capabilities(self) -> &'static CapabilityTable {
        match self {
            AgentKind::Claude => &crate::claude::CAPABILITIES,
            AgentKind::Codex => &crate::codex::CAPABILITIES,
            AgentKind::Pi => &crate::pi::CAPABILITIES,
        }
    }
}

/// How a session begins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionStart {
    New,
    /// Continue a native session.
    Resume {
        session: String,
    },
    /// A new native session branched from an existing one. `at` is the native
    /// message (Claude), turn (Codex) or count of user messages (Pi) to
    /// branch after; `None` copies all.
    Fork {
        session: String,
        at: Option<String>,
    },
}

/// The chat's permission policy (D14), applied at the next turn boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionPolicy {
    /// Reads run; changes and commands require approval.
    Ask,
    /// Edits run, commands and non-read-only tools ask.
    #[default]
    Auto,
    /// No confirmations. Never drops project instructions, skills or MCP.
    FullAccess,
    /// Read-only until a plan is approved.
    Plan,
    /// The dispatcher's lockdown: only Aitvaras's MCP tools and web search.
    Lockdown,
}

/// The user's answer to a [`crate::RequestKind`].
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// Run the tool, optionally with edited input. "Always allow in this
    /// project" is a policy grant above the adapter; the adapter sees Allow.
    Allow {
        updated_input: Option<Value>,
    },
    /// The tool doesn't run; the model sees the reason and the turn goes on.
    Deny {
        reason: String,
    },
    ApprovePlan,
    RejectPlan {
        feedback: String,
    },
    /// Answers keyed by [`crate::Question::id`].
    Answers(BTreeMap<String, Vec<String>>),
}

/// One agent session behind one CLI process.
///
/// Methods take `&self`, so a caller can wait on [`Agent::next_event`] while
/// sending answers or interrupts from elsewhere. `next_event` is
/// cancel-safe.
#[async_trait]
pub trait Agent: Send + Sync {
    fn kind(&self) -> AgentKind;
    fn capabilities(&self) -> &'static CapabilityTable;
    /// Handshake with the CLI and start, resume or fork the session.
    async fn start(&self, start: SessionStart) -> Result<(), AgentError>;
    /// Whether this message reaches the model with the turn facts attached.
    fn takes_facts(&self, _input: &TurnInput) -> bool {
        true
    }
    /// Sends a user input that starts a turn.
    async fn send(&self, input: TurnInput) -> Result<CatchUp, AgentError>;
    /// Gives a user input to the running turn without stopping it (chat.md,
    /// "A message into the running turn"). [`AgentEvent::InputAccepted`]
    /// says when the agent has it. An error means that it has nothing of it,
    /// also when no turn runs: this never starts one.
    async fn steer(&self, _input: TurnInput) -> Result<(), AgentError> {
        Err(AgentError::Unsupported(crate::Feature::Steering))
    }
    /// Takes back an input given with [`Agent::steer`]. False when the agent
    /// has it already or doesn't give it back.
    async fn take_back(&self, _input: InputId) -> bool {
        false
    }
    /// The next event, or `None` after the CLI exited and every event was
    /// delivered.
    async fn next_event(&self) -> Option<AgentEvent>;
    /// When the CLI last sent anything but news of a retry, also what no
    /// event carries (a subagent's steps). `None`: unknown.
    fn last_sign(&self) -> Option<tokio::time::Instant> {
        None
    }
    /// When the provider last answered: part of a message, of its thinking
    /// or a call. Only that shows that its connection works.
    fn last_answer(&self) -> Option<tokio::time::Instant> {
        None
    }
    /// Whether commands or subagents may go on after their call or their
    /// turn. They end with the process.
    fn works_in_background(&self) -> bool {
        false
    }
    async fn answer(&self, request: &RequestId, answer: Answer) -> Result<(), AgentError>;
    async fn interrupt(&self) -> Result<(), AgentError>;
    /// Native compaction. Agents without it return
    /// [`AgentError::Unsupported`], and the chat layer compacts.
    async fn compact(&self) -> Result<(), AgentError>;
    async fn set_policy(&self, policy: PermissionPolicy) -> Result<(), AgentError>;
    async fn shutdown(&self);
    /// The models and effort levels the CLI offers (#282), after
    /// [`Agent::start`]. Empty when the CLI reports none.
    async fn models(&self) -> Result<Vec<crate::models::ModelInfo>, AgentError> {
        Ok(Vec::new())
    }
}

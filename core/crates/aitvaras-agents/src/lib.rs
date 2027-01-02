//! Agents behind one trait (D12).
//!
//! Every external agent (Claude Code, Codex, later Copilot, opencode and the
//! built-in agent) is an [`Agent`]. An adapter turns its CLI's native protocol
//! into [`AgentEvent`]s and turns Aitvaras's actions (send, answer, interrupt,
//! compact, policy) into native frames. What an adapter can do natively is
//! declared in its [`CapabilityTable`]; everything else uses the generic
//! version of the feature, which works with every agent.
//!
//! Adapters talk to their CLI through a line-based [`Transport`], so tests
//! replay recorded CLI sessions instead of running the real CLIs
//! (`aitvaras-testkit`, docs/TESTING.md).
//!
//! Aitvaras's transcript is built only from the live event stream (D11). No
//! adapter reads native session files.

mod agent;
pub mod capability;
pub mod claude;
mod claude_usage;
pub mod cli_home;
pub mod codex;
mod error;
mod event;
pub mod input;
pub mod launch;
mod link;
pub mod login;
pub mod models;
pub mod pi;
pub mod pi_release;
pub mod probe;
mod registries;
pub mod sandbox;
pub mod skills;
pub mod steps;
pub mod transcript;
mod transport;
pub mod user_shell;

pub use agent::{Agent, AgentKind, Answer, PermissionPolicy, SessionStart};
pub use aitvaras_model::attachment::{AttachmentRef, SentCopy};
pub use capability::{CapabilityTable, Feature, Generic, Support};
pub use error::AgentError;
pub use event::{
    AgentEvent, CommandInfo, CompactTrigger, FailureKind, InputId, McpServerInfo, PlanStep,
    Question, QuestionOption, RateLimit, RequestId, RequestKind, RetryCause, Role, SetupReport,
    StepStatus, ToolStatus, TurnOrigin, TurnOutcome, Usage, WakeReason,
};
pub use input::{Attachment, CatchUp, MAX_INLINE_PDF, TurnInput};
pub use launch::{McpOrigin, McpReach};
pub use models::ModelInfo;
pub use transport::{
    LaunchModel, MAX_LINE_BYTES, Prepared, ProcessSpec, ProcessTransport, Transport, TransportError,
};

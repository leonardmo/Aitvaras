//! The policy every side effect passes (D14).
//!
//! - [`decide`]: the rule itself, a pure function of the mode (Ask / Auto /
//!   Full access), the risk level, whether an exact grant exists and, for
//!   changes in Auto, the reviewer's verdict (D33). Never of the tool's
//!   name or input text (#104).
//! - [`CallReview`]: the reviewer for one call, which the caller supplies
//!   ([`Engine::invoke_reviewed`]).
//! - [`Engine`]: runs tool calls through the rule. Calls the mode asks for
//!   without a grant wait on an approval card until the user answers (no
//!   timeout). Every non-read call ends in exactly one activity entry,
//!   whatever happens: it ran, failed, was denied, stopped, dropped, or the
//!   app ended while it waited.
//! - [`ToolRegistry`]: the tools this peer can run.
//! - [`marks`]: an MCP tool's mark (read, change, critical) from its
//!   annotations and the user's choice.

mod engine;
pub mod marks;
mod registry;
mod retention;
mod review;
mod rule;

pub use engine::{
    CallResult, DecisionError, Engine, FullAccess, PolicyError, STOPPED_WHILE_RUNNING, StopReason,
    StopWatch, Stopped, ToolCall,
};
pub use registry::ToolRegistry;
pub use review::{CallReview, ReviewVerdict};
pub use rule::{Review, Verdict, decide, reviews};

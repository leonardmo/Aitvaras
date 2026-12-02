//! The policy every side effect passes (D14).
//!
//! - [`decide`]: the rule itself, a pure function of the risk level and
//!   whether an exact grant exists. Never of the tool's name or input text
//!   (#104).
//! - [`Engine`]: runs tool calls through the rule. `confirmable` calls
//!   without a grant wait on an approval card until the user answers (no
//!   timeout). Every non-read call ends in exactly one activity entry,
//!   whatever happens: it ran, failed, was denied, stopped, dropped, or the
//!   app ended while it waited.
//! - [`ToolRegistry`]: the tools this peer can run.

mod engine;
mod registry;
mod rule;

pub use engine::{CallResult, DecisionError, Engine, PolicyError, STOPPED_WHILE_RUNNING, ToolCall};
pub use registry::ToolRegistry;
pub use rule::{Verdict, decide};

use crate::capability::Feature;
use crate::transport::TransportError;

/// Why an agent action failed. Messages never contain raw CLI output, which
/// can hold private data; they name a category.
#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("the agent CLI is not installed")]
    NotInstalled,
    #[error("the agent CLI is signed out")]
    SignedOut,
    #[error("the agent CLI version {0} is not supported")]
    Incompatible(String),
    #[error("the agent CLI uses an API key; Aitvaras only uses subscription logins (D13)")]
    ApiKeyLogin,
    #[error("transport: {0}")]
    Transport(#[from] TransportError),
    #[error("the agent CLI sent a frame Aitvaras can't use: {0}")]
    Protocol(&'static str),
    #[error("not possible right now: {0}")]
    InvalidState(&'static str),
    #[error("no pending request with that ID")]
    UnknownRequest,
    #[error("the answer doesn't fit the request: {0}")]
    InvalidAnswer(&'static str),
    #[error("{0:?} has no native version for this agent; use the generic one")]
    Unsupported(Feature),
}

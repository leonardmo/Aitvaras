//! Why a web server couldn't connect or list its tools, in Aitvaras's words
//! and at most a status code. A server's own text never gets this far (D19).

use std::error::Error;

use aitvaras_model::ConnectProblem;
use rmcp::service::{ClientInitializeError, ServiceError};
use rmcp::transport::streamable_http_client::{
    AuthRequiredError, InsufficientScopeError, StreamableHttpError,
};

use crate::oauth::{SignInError, Wanted, status, wants_sign_in};

/// What a request went out with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sent {
    Nothing,
    Key,
    SignIn,
}

/// One failed request, as much of it as counts.
#[derive(Clone, Debug)]
pub(crate) struct Refusal {
    /// Set when the server wants a sign-in, should it have one.
    pub(crate) wanted: Option<Wanted>,
    pub(crate) problem: ConnectProblem,
}

impl Refusal {
    pub(crate) fn new(error: &(dyn Error + 'static), sent: Sent) -> Self {
        Self {
            wanted: wants_sign_in(error),
            problem: problem(error, sent),
        }
    }
}

pub(crate) fn problem(error: &(dyn Error + 'static), sent: Sent) -> ConnectProblem {
    let mut next = Some(error);
    while let Some(error) = next {
        if let Some(problem) = known(error, sent) {
            return problem;
        }
        next = error.source();
    }
    // It answered, but not with what was asked for.
    ConnectProblem::Protocol
}

/// Whether the answer was longer than the MCP library reads at once.
pub(crate) fn is_too_large(error: &(dyn Error + 'static)) -> bool {
    let mut next = Some(error);
    while let Some(error) = next {
        if matches!(
            error.downcast_ref(),
            Some(ServiceError::ResponseTooLarge { .. })
        ) || matches!(
            error.downcast_ref::<StreamableHttpError<reqwest::Error>>(),
            Some(StreamableHttpError::ResponseBodyTooLarge { .. })
        ) {
            return true;
        }
        next = error.source();
    }
    false
}

fn known(error: &(dyn Error + 'static), sent: Sent) -> Option<ConnectProblem> {
    if error.is::<AuthRequiredError>() {
        return Some(refused(401, sent));
    }
    if error.is::<InsufficientScopeError>() {
        return Some(refused(403, sent));
    }
    match status(error) {
        Some(status @ (401 | 403)) => return Some(refused(status, sent)),
        Some(status) => return Some(ConnectProblem::Status(status)),
        None => {}
    }
    if let Some(error) = error.downcast_ref::<StreamableHttpError<reqwest::Error>>() {
        return match error {
            StreamableHttpError::Client(error) if error.is_timeout() => {
                Some(ConnectProblem::Timeout)
            }
            StreamableHttpError::Client(error) if error.is_builder() => {
                Some(ConnectProblem::Address)
            }
            StreamableHttpError::Client(error) if error.is_connect() || error.is_request() => {
                Some(ConnectProblem::Unreachable)
            }
            StreamableHttpError::Io(_) => Some(ConnectProblem::Unreachable),
            StreamableHttpError::Auth(_) => {
                Some(ConnectProblem::SignIn(SignInError::Unreachable.to_string()))
            }
            StreamableHttpError::ReservedHeaderConflict(_) => Some(ConnectProblem::Address),
            StreamableHttpError::ReinitializationFailed(_) => Some(ConnectProblem::Error),
            StreamableHttpError::SessionRecoveryTimeout
            | StreamableHttpError::ControlRequestTimeout => Some(ConnectProblem::Timeout),
            _ => None,
        };
    }
    if let Some(ClientInitializeError::JsonRpcError(_)) = error.downcast_ref() {
        return Some(ConnectProblem::Error);
    }
    match error.downcast_ref()? {
        ServiceError::McpError(_) => Some(ConnectProblem::Error),
        ServiceError::Timeout { .. } => Some(ConnectProblem::Timeout),
        _ => None,
    }
}

fn refused(status: u16, sent: Sent) -> ConnectProblem {
    match sent {
        Sent::Key => ConnectProblem::KeyRefused,
        Sent::Nothing => ConnectProblem::KeyMissing,
        // Signed in, and still not allowed.
        Sent::SignIn => ConnectProblem::Status(status),
    }
}

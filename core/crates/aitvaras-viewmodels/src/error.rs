use aitvaras_contain::Caught;
use aitvaras_model::CardState;
use aitvaras_policy::{DecisionError, PolicyError};
use aitvaras_store::StoreError;

/// Errors an app sees. Each carries a message fit to show.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum CoreError {
    /// The thing doesn't exist (or the ID is malformed).
    #[error("{message}")]
    NotFound { message: String },
    /// Someone else answered first; nothing changed.
    #[error("{message}")]
    AlreadyDecided { message: String },
    /// The request can't be done as asked.
    #[error("{message}")]
    Invalid { message: String },
    /// Storage failed; the message is for the log.
    #[error("{message}")]
    Storage { message: String },
    /// Another device didn't answer (offline, not paired, or too old).
    #[error("{message}")]
    Unreachable { message: String },
    /// That device doesn't let this one use it (D35). The app offers to
    /// allow it.
    #[error("{message}")]
    NotAllowed { message: String },
    /// Git's state disagrees with what Aitvaras recorded for a chat's
    /// worktree (a branch switched or rebased by hand). The app offers to
    /// accept git's state (`accept_git_state`) and try again.
    #[error("{message}")]
    GitStateChanged { message: String },
}

impl CoreError {
    pub(crate) fn not_found(what: &str) -> Self {
        CoreError::NotFound {
            message: format!("{what} not found"),
        }
    }
}

impl From<Caught> for CoreError {
    fn from(caught: Caught) -> Self {
        CoreError::Storage {
            message: caught.to_string(),
        }
    }
}

impl From<StoreError> for CoreError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::NotFound(what) => CoreError::not_found(what),
            StoreError::Invalid(message) => CoreError::Invalid { message },
            StoreError::TurnedDown(_) => CoreError::Invalid {
                message: "You turned this down earlier in this chat.".into(),
            },
            StoreError::TurnedDownByParent(_) => CoreError::Invalid {
                message: "The parent chat turned this down earlier.".into(),
            },
            StoreError::Refused(message) => CoreError::Invalid {
                message: message.to_owned(),
            },
            StoreError::WritePanicked(caught) => caught.into(),
            error => CoreError::Storage {
                message: error.to_string(),
            },
        }
    }
}

impl From<DecisionError> for CoreError {
    fn from(error: DecisionError) -> Self {
        match error {
            DecisionError::NotFound => CoreError::not_found("approval card"),
            DecisionError::AlreadyDecided(CardState::Expired) => CoreError::AlreadyDecided {
                message: "This expired: the agent stopped waiting for it. Nothing ran.".into(),
            },
            DecisionError::AlreadyDecided(_) => CoreError::AlreadyDecided {
                message: "This was already answered.".into(),
            },
            DecisionError::WrongScope
            | DecisionError::NoProjectForGrant
            | DecisionError::NoGrantForBlock
            | DecisionError::OnceOnly => CoreError::Invalid {
                message: error.to_string(),
            },
            DecisionError::Store(error) => error.into(),
        }
    }
}

impl From<PolicyError> for CoreError {
    fn from(error: PolicyError) -> Self {
        match error {
            PolicyError::UnknownTool(name) => CoreError::not_found(&format!("tool {name}")),
            PolicyError::Store(error) => error.into(),
            PolicyError::ToolFailed(message) => CoreError::Storage { message },
        }
    }
}

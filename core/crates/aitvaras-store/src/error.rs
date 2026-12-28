use aitvaras_sync::ClockError;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("stored data is malformed: {0}")]
    Corrupt(String),
    #[error("the database has schema version {found}; this app knows up to {known}")]
    NewerSchema { found: u32, known: u32 },
    #[error("clock: {0}")]
    Clock(#[from] ClockError),
    #[error("the store is closed")]
    Closed,
    #[error("no such {0}")]
    NotFound(&'static str),
    #[error("{0}")]
    Refused(&'static str),
    /// The user said no to this proposal earlier in the chat. Worded for the
    /// agent; its call's row keeps the ID and offers the user Allow Again.
    #[error(
        "The user turned this proposal down earlier in this chat. Don't send it again unless they \
         allow it: Allow Again at this answer in the chat lets you propose it once more. \
         Proposal ID: {0}"
    )]
    TurnedDown(uuid::Uuid),
    /// The same after a no of the parent chat's agent.
    #[error(
        "The agent of the parent chat turned this proposal down earlier, not the user. Don't send \
         it again unless the user allows it: Allow Again at this answer in the chat lets you \
         propose it once more. Proposal ID: {0}"
    )]
    TurnedDownByParent(uuid::Uuid),
    /// Input that fails validation, with the reason for the user.
    #[error("{0}")]
    Invalid(String),
    /// A mistake in the code of a write: rolled back, nothing of it stays.
    #[error("{0}")]
    WritePanicked(aitvaras_contain::Caught),
}

impl From<serde_json::Error> for StoreError {
    fn from(error: serde_json::Error) -> Self {
        StoreError::Corrupt(error.to_string())
    }
}

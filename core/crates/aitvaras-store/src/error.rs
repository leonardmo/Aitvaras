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

//! The Auto reviewer as the policy sees it (D33): one more input to the
//! rule, supplied by the caller for one call. The caller knows what the
//! reviewer needs (the user's messages, the project); the policy only asks
//! for the verdict, and only where the rule uses it ([`crate::reviews`]).

use async_trait::async_trait;

/// What the reviewer says about one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewVerdict {
    Allow,
    /// The call becomes a card with this reason.
    Block {
        reason: String,
    },
}

/// Judges one call. It fails closed: an implementation answers `Block`
/// for an error, a timeout or an answer it can't read, never `Allow`.
#[async_trait]
pub trait CallReview: Send + Sync {
    async fn review(&self) -> ReviewVerdict;
}

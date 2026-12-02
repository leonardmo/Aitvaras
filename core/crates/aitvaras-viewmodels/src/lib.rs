//! Screen state for every app (D6).
//!
//! The core owns what each screen shows. An app subscribes to a screen with
//! a listener and gets one ordered stream of patch batches: first a `Reset`
//! with the whole visible state, then only what changed. Apps never poll and
//! never re-read whole lists.
//!
//! - **Coalesced.** A screen sends at most one batch per frame
//!   ([`CoreConfig::frame`]); the first change after a quiet moment goes out
//!   at once, so a click shows its result within one frame.
//! - **Windowed.** Long lists ([`activity`]) are subscribed as a window: the
//!   end of the list ("following") or a range around one entry. Only rows in
//!   the window cross to the app, however long the list is.
//! - **Plain data.** Every screen type is records and enums, serializable with
//!   serde, with UniFFI derives behind the `ffi` feature: the same definitions
//!   generate the Swift and Kotlin types and, later, the remote protocol.
//!
//! The patch types are applied in order; after each batch the app's copy
//! equals the screen's state (property-tested in `tests/`).

pub mod activity;
pub mod approvals;
mod core;
pub mod demo;
mod diff;
mod error;
pub mod metrics;
pub mod projects;
mod subscription;

pub use crate::core::{Core, CoreConfig, MAX_PROJECT_NAME, MAX_SEARCH_HITS};
pub use activity::{
    ActivityHit, ActivityListener, ActivityOutcome, ActivityPatch, ActivityRow, ActivitySearch,
    WindowRequest,
};
pub use approvals::{ApprovalCardView, ApprovalsListener, ApprovalsPatch};
pub use demo::DemoAction;
pub use error::CoreError;
pub use metrics::MetricsSnapshot;
pub use projects::{ProjectRow, ProjectsListener, ProjectsPatch};
pub use subscription::{ActivitySubscription, Subscription};

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();

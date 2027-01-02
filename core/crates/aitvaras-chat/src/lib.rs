//! Chats (docs/features/chat.md).
//!
//! [`ChatService`] runs every chat this device owns (D11):
//!
//! - **Transcript.** Each agent event goes through the transcript reducer
//!   (`aitvaras_agents::transcript`), and every new or changed row is
//!   stored. The stored transcript is the only record of the chat; the
//!   native session is kept only to resume it.
//! - **Approvals (D14).** An agent's request to run a tool becomes a
//!   `confirmable` call through the policy engine: an approval card, an
//!   exact grant for "Always allow in this project", and an activity entry.
//!   Deny gives the agent the reason and its turn goes on.
//! - **Tools.** Each launch gets Aitvaras's tools and the user's MCP servers
//!   through the MCP gateway, with a token that ends with it
//!   ([`ChatGateway`]).
//! - **Live state.** Streaming text isn't stored; it's announced to the
//!   screens, which coalesce it per frame.
//!
//! Agents start through a [`Launcher`]: the real CLIs in the app
//! ([`CliLauncher`]), recorded sessions in tests.

pub mod attachments;
mod bridge;
pub mod caches;
pub mod copies;
mod edit_audit;
mod findings;
mod gateway;
pub mod git;
pub mod github;
mod grants;
pub mod handover;
mod launcher;
mod local_models;
mod network;
pub mod plain;
mod review;
pub mod servers;
mod service;
mod title;

/// The Auto reviewer (D33), for launchers' [`Launcher::reviewer`].
pub use aitvaras_review as reviewer;
pub use bridge::{Backend, agent_name, agent_title, backend_title, runs_command, summarize};
pub use gateway::{ChatGateway, ChatLaunch, Helper};
pub use launcher::{CliLauncher, LaunchError, LaunchMode, Launched, Launcher, LocalModels, Offer};
pub use local_models::{
    ServerModels, chosen as chosen_model, model_choice, note as model_note, unusable,
};
pub use network::{Network, Route, SystemNetwork};
pub use service::{
    BRANCH_PREFIX, BackendSession, COMMIT_TOOL, CONTINUE_TEXT, Changes, ChatError, ChatService,
    CodeHere, DISCARD_TOOL, Disagreement, Draft, Explains, FLAGGED, HandoverAnswer, HandoverCard,
    HandoverState, Live, MAX_MESSAGE_BYTES, ModelState, NEEDS_LOCAL_REVIEWER, OpenRequest,
    PULL_REQUEST_TOOL, PUSH_TOOL, QueueHold, Returned, Reviewing, RunningChat, SENSITIVE_TOOL,
    STOPS_WITHIN, SendTiming, SensitiveQuestion, Sent, Sibling, StartOptions, Stuck, StuckKind,
    ToolReview, TurnContext, Under, WorktreeRemoval, backend_sessions, files_changed,
    general_folder, handover_state, model_state, newer, newer_for, ordered_files, parse_agent,
    parse_backend, pin_choice, pin_default, reviewer_of, short_id, wakes_parent,
};
pub use title::placeholder_title;

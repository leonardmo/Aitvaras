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

pub mod access;
mod accounts;
mod activity;
mod agent_choice;
mod app_database;
pub mod app_update;
pub mod approvals;
mod caches;
pub mod changes;
pub mod chats;
pub mod code;
pub mod commands;
mod core;
pub mod demo;
pub mod device_files;
mod diff;
mod error;
pub mod files;
pub mod folders;
pub mod links;
pub mod logins;
pub mod markdown;
pub mod mcp_servers;
pub mod mcp_sign_in;
pub mod memory;
pub mod metrics;
pub mod mirrors;
pub mod model_servers;
pub mod moves;
mod network;
mod next_start;
mod notify;
mod outdated;
pub mod permissions;
pub mod pictures;
pub mod programs;
pub mod project_status;
pub mod projects;
pub mod proposals;
pub mod remote;
mod repo_servers;
mod reviews;
mod said;
pub mod settings;
pub mod streaming;
pub mod subchats;
mod subscription;
pub mod transcript;
pub mod turn_activity;
mod turn_facts;
pub mod turn_flow;
pub mod updates;
pub mod usage;
pub mod waiting;
pub mod web_search;
mod window;

#[doc(hidden)]
pub use crate::core::attention::Pace as AttentionPace;
pub use crate::core::commands::{CommandStart, CommandStop, RunCommand};
pub use crate::core::conversation::MessageTool;
pub use crate::core::dictation::{
    DictationListener, DictationProblem, DictationRecording, DictationStage, DictationView,
    SPEECH_MODEL_TOOL, SpeechModel, SpeechModelState, dictation_notices,
};
pub use crate::core::find::{ChatMatches, ChatSearch};
pub use crate::core::history::HistoryTool;
pub use crate::core::presence::{ActiveChat, DeviceActivity, ProjectChats};
pub use crate::core::subchats::AskTool;
pub use crate::core::work::WorkListener;
pub use crate::core::workers::{WorkerCard, WorkerChoice, WorkerEdit, WorkerState, WorkerTool};
pub use crate::core::{
    AgentSource, Core, CoreConfig, LoginRequest, MAX_PROJECT_NAME, MAX_SEARCH_HITS, MeshSetup,
    QuestionAnswer, RemoteDevice, UpdateWishes,
};
pub use access::{
    ACCESS_TOOL, AccessAsk, AccessAskCard, AccessAskLine, AccessLine, AccessRow, access_ask_card,
    access_lines,
};
pub use accounts::{
    ACCOUNTS_TOOL, AgentAccount, AgentPick, AgentsListener, AgentsView, BundledPi, pi_notices,
    ships_pi,
};
pub use activity::{
    ActivityHit, ActivityListener, ActivityOutcome, ActivityPatch, ActivityRow, ActivitySearch,
    WindowRequest,
};
pub use agent_choice::{SwitchNote, account_label, switch_notes};
pub use aitvaras_chat::Helper as GatewayHelper;
pub use aitvaras_store::accepted::DeviceRole;
pub use app_database::{AppDatabase, OpenError};
pub use app_update::{AppInstaller, AppReleases, PackageInstaller};
pub use approvals::{
    ApprovalCardView, ApprovalsListener, ApprovalsPatch, ExplainTarget, ServerAskView,
    ServerChoiceView, ServerConfirmView,
};
pub use changes::{
    ChangedFileRow, ChangesView, FileChangeKind, ForgeName, PullRequestDraft, WorktreeRemovalResult,
};
pub use chats::{
    ChatAgent, ChatDraft, ChatLink, ChatMode, ChatModel, ChatState, ChatSummary, ChatWorktree,
    ChatsListener, ChatsPatch, DraftChoice, DraftDevice, DraftPick, DraftPlace, MirrorsListener,
    MirrorsPatch, NewerModel,
};
pub use code::{ProjectSetup, SetupState};
pub use commands::{
    CommandRow, CommandState, CommandsListener, TerminalColor, TerminalCursor, TerminalInput,
    TerminalKey, TerminalLine, TerminalListener, TerminalPatch, TerminalSpan, TerminalStyle,
};
pub use core::mcp_connect::McpConnection;
pub use demo::DemoAction;
pub use device_files::{FileRow, FileSent, FileState, FilesListener, FilesPatch};
pub use error::CoreError;
pub use files::{ProjectFile, ProjectFiles};
pub use folders::{FolderEntry, FolderListing};
pub use links::ProjectLink;
pub use logins::{Checked, CliRow, LoginRow, LoginStage, SignInCli, SignInState};
pub use mcp_servers::{
    McpProjectSwitch, McpServerInput, McpServerKind, McpServerRow, McpServersListener,
    McpServersPatch, McpSettingInput, McpToolRow, ToolMarkKind, ToolMarkView,
};
pub use mcp_sign_in::{McpSignIn, McpSignInStatus, McpSignInsListener};
pub use memory::{
    MemoryActorView, MemoryChangeKind, MemoryChangeRow, MemoryEditInput, MemoryField, MemoryFilter,
    MemoryKindFilter, MemoryLineKind, MemoryLineView, MemoryListener, MemoryPageItem,
    MemoryPageRow, MemoryPatch, MemoryRefView, MemoryReplacementView, MemoryRow, MemoryScopeFilter,
    MemoryScopeInput, MemorySection, MemoryStateFilter, MemoryStateView, MemorySubscription,
    MemoryUndoView, NewMemoryInput,
};
pub use metrics::MetricsSnapshot;
pub use mirrors::MirroredChat;
pub use model_servers::{
    LocalModel, LocalModelState, MODEL_SERVERS_TOOL, ModelFit, ModelServerKind, ModelServerRow,
    ModelServerTrust, ModelServersListener, OLLAMA_ADDRESS, ServerModel, local_model,
};
pub use moves::{FolderDifferences, MoveOptions, MovePreview, MoveStarted};
pub use network::{AddressLabel, AddressRow, NetworkView};
pub use next_start::{NextStart, next_start};
pub use outdated::OutdatedAgent;
pub use programs::AgentProgram;
pub use project_status::{ChatSignal, ProjectStatus, ProjectStatusKind, SubchatSignal};
pub use projects::{
    NewChatsRunOn, NewProject, NewProjectFolder, ProjectMirrors, ProjectRow, ProjectStorage,
    ProjectsListener, ProjectsPatch,
};
pub use remote::Network;
pub use remote::devices::{
    DeviceDetails, DeviceLink, DeviceListener, DevicePatch, DeviceRow, DeviceUpdate,
    DevicesListener, DevicesPatch, ToolRow,
};
pub use remote::group::{GroupListener, GroupPatch, GroupView, PairingOffer};
pub use remote::join::{GroupState, WaitingDevice};
pub use remote::keys::{DeviceKeyStore, DeviceSecrets, KeyStoreError};
pub use reviews::{ReviewGroup, ReviewOffer, ReviewState, ReviewView};
pub use subchats::{SubchatRow, SubchatsListener, SubchatsPatch};
pub use subscription::{Subscription, WindowSubscription};
pub use transcript::{
    AttachmentKind, AttachmentView, BackendSessionView, ContextGauge, HandoverCardView,
    HandoverView, MarkerTone, QuestionOptionView, QuestionView, ReviewStage, ReviewingView,
    ServerView, SettledMark, SettledView, StreamChange, Streaming, ToolReviewView, ToolRowState,
    TranscriptItem, TranscriptListener, TranscriptLive, TranscriptPatch, TranscriptRow,
};
pub use turn_activity::{
    ActivityEntry, ActivityKind, ActivityStep, ActivityStepState, StuckKind, TurnActivity,
    TurnPhase, TurnStuck,
};
pub use turn_facts::{CheckResult, FileChange};
pub use turn_flow::{
    HandoverChoice, QueuedMessage, ReturnedMessage, SendTiming, StopActions, TurnAction,
    UsageLimitOptions,
};
pub use updates::{AgentCopy, UPDATE_TOOL, UpdateStep, UpdateTo};
pub use usage::{AgentUsage, UsageLimitView, UsageListener, UsagePatch, capsule_limits};
pub use waiting::{WaitingCard, WaitingDesk, WaitingPlace, WaitingShown, WaitingView};
pub use web_search::{
    SearchServiceChoice, SearchServiceKind, WEB_SEARCH_SERVICE_TOOL, WebSearchInput,
    WebSearchListener, WebSearchService, WebSearchView, search_service_choices,
};

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();

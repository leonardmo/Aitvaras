//! Records: the state the store keeps and the view models show.

use serde::{Deserialize, Serialize};

use crate::id::{ActivityId, CardId, InvocationId, ProjectId};
use crate::provenance::Provenance;
use crate::risk::Risk;
use crate::tool::DefinitionHash;
use crate::warning::CommandWarning;

/// A project (replicated through the op log, D8).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    /// Milliseconds since the Unix epoch.
    pub created_ms: u64,
}

/// Where a project's files live and so how a chat's files move (D22).
/// Replicated with the project; projects from before it are linked folders.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(
    tag = "mode",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum StorageMode {
    /// A git repository: each device has its own clone; a chat's branch and
    /// uncommitted work move with it.
    Git,
    /// A folder per device that the user keeps in sync with their own tool.
    #[default]
    LinkedFolder,
    /// Files stay on one device (its mesh ID, hex); chats run only there.
    OneDevice { device: String },
}

/// Which device a project's new chats preselect (devices-and-sync.md,
/// "Where chats run"). Replicated, so "this device" means whichever device
/// the user starts the chat from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RunsOn {
    #[default]
    ThisDevice,
    /// One device (its mesh ID, hex), such as the server.
    Device { device: String },
    /// The composer asks each time.
    Ask,
}

/// Which devices keep read-only mirrors of a project's chats (D11).
/// Replicated with the project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum MirrorSetting {
    #[default]
    AllDevices,
    /// These devices (mesh IDs, hex) and no others. Mirrors pass on only
    /// through them, so a device that should relay (the server) is named
    /// too; the app suggests it.
    Selected { devices: Vec<String> },
    /// No mirrors: a chat shows only while its owner is online.
    Off,
}

impl MirrorSetting {
    /// Whether `device` (mesh ID, hex) keeps mirrors, and may be given
    /// them.
    pub fn keeps(&self, device: &str) -> bool {
        match self {
            MirrorSetting::AllDevices => true,
            MirrorSetting::Selected { devices } => devices.iter().any(|d| d == device),
            MirrorSetting::Off => false,
        }
    }
}

/// A project's replicated settings besides its name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSettings {
    pub storage: StorageMode,
    pub runs_on: RunsOn,
    pub mirrors: MirrorSetting,
    /// What the user tells every agent in this project, sent with each
    /// launch. Written only by the user; empty for none.
    #[serde(default)]
    pub instructions: String,
    /// The device (mesh ID, hex) the project was started for: where it got
    /// its first folder. None for General and older projects.
    #[serde(default)]
    pub created_on: Option<String>,
    #[serde(default)]
    pub code: ProjectCode,
}

/// Where a project's files can come from: what lets a device tell a folder
/// that is new from one that is empty although it shouldn't be.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCode {
    /// The repository's address, without a password. It comes from another
    /// device: parse it before use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The device (mesh ID, hex) that had files in its folder first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
}

/// "Always allow in this project": an exact grant for one tool definition in
/// one project (D14). It stops applying when the definition hash changes.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Grant {
    pub project: ProjectId,
    pub tool: String,
    pub definition_hash: DefinitionHash,
}

/// Why a card is there when a call is longer than the Auto reviewer reads
/// (D33). It judged nothing, so the apps show this as a note, not as
/// something it stopped.
pub const TOO_LONG_TO_REVIEW: &str = "Too long to check automatically. Please look at it yourself.";

/// The reason on the card of a post or a push in Auto where no reviewer runs,
/// as on Pi: a note like [`TOO_LONG_TO_REVIEW`], not a warning.
pub const NO_REVIEWER: &str = "No reviewer could check this, so it's yours to decide.";

/// An approval card: a `confirmable` effect waiting for the user. Cards wait
/// until answered; there is no timeout (D14).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalCard {
    pub id: CardId,
    pub invocation: InvocationId,
    pub project: Option<ProjectId>,
    pub tool: String,
    pub tool_title: String,
    pub definition_hash: DefinitionHash,
    pub risk: Risk,
    /// What runs, in one line ("Write notes.md").
    pub summary: String,
    /// The exact input, shown in the card's detail block.
    pub detail: String,
    /// What the command deserves a second look for (D30). Information only.
    #[serde(default, deserialize_with = "CommandWarning::read_list")]
    pub warnings: Vec<CommandWarning>,
    /// Why the Auto reviewer blocked the call, when the card is there
    /// because of it (D33).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    /// No grant covers the call, so the card can only be allowed once.
    #[serde(default)]
    pub once_only: bool,
    pub provenance: Provenance,
    pub created_ms: u64,
    pub state: CardState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum CardState {
    Pending,
    Approved {
        scope: ApprovalScope,
        /// The other device the user answered on, by its name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<String>,
    },
    Denied {
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<String>,
    },
    /// The invocation was stopped before anyone decided.
    Cancelled,
    /// The app ended while the card was pending; the call that waited for it
    /// no longer exists.
    Interrupted,
    /// The agent stopped waiting for the answer, so the call never ran.
    Expired,
}

impl CardState {
    pub fn is_pending(&self) -> bool {
        matches!(self, CardState::Pending)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalScope {
    /// Explicit bidirectional connection between two chats (D34).
    Pair,
    /// Allow once.
    Once,
    /// Always allow this exact tool definition in this project.
    Project,
    /// The answer to a card for servers (D42): a bit for each, in the card's
    /// order. `Once` there is only looking, at all of them.
    Servers {
        look: u16,
        /// Look and change.
        change: u16,
        /// Always in this project.
        always: bool,
    },
}

/// How an effect came to run, or why it didn't.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "by")]
pub enum DecidedBy {
    /// Its risk level allows it without asking in the call's mode.
    Policy,
    /// It ran without asking because the mode was Full access.
    FullAccess,
    /// An existing grant for this exact definition in this project.
    Grant,
    /// The user approved the card.
    User { scope: ApprovalScope },
    /// The Auto reviewer let it through (D33).
    Reviewer,
}

/// The result of one non-read invocation, as the activity log records it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum Outcome {
    Succeeded {
        decided_by: DecidedBy,
    },
    Failed {
        decided_by: DecidedBy,
        error: String,
    },
    /// The user denied it; the tool didn't run.
    Denied {
        reason: Option<String>,
    },
    /// Stopped while waiting for a decision; the tool didn't run.
    Cancelled,
    /// The app ended while it waited for a decision; the tool didn't run.
    Interrupted,
    /// The agent stopped waiting for the decision; the tool didn't run.
    Expired,
}

impl Outcome {
    /// Whether the tool actually ran.
    pub fn ran(&self) -> bool {
        matches!(self, Outcome::Succeeded { .. } | Outcome::Failed { .. })
    }
}

/// One entry in the append-only activity log (D14).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityEntry {
    pub id: ActivityId,
    /// Position in this device's log; strictly increasing, assigned by the
    /// store.
    pub seq: u64,
    pub invocation: InvocationId,
    pub project: Option<ProjectId>,
    pub tool: String,
    pub risk: Risk,
    pub summary: String,
    pub detail: Option<String>,
    /// Warnings as the user reads them (D30): "Deletes files" for one
    /// command, "2 deleted files" for a turn's.
    #[serde(default)]
    pub warnings: Vec<String>,
    pub outcome: Outcome,
    pub provenance: Provenance,
    pub created_ms: u64,
}

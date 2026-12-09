//! The Changes view and chat worktrees as apps see them (chat.md, "Git,
//! worktrees, forge"). Git's state isn't stored, so these are answers to a
//! request, not a subscription: the app asks again when a turn ends or the
//! view opens.

use aitvaras_chat::git::{ChangedFile, FileChange, ForgeKind, PullRequest};
use aitvaras_chat::{Changes, WorktreeRemoval};
use serde::{Deserialize, Serialize};

/// How a file changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum FileChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    TypeChanged,
    Untracked,
    Conflicted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ChangedFileRow {
    /// Relative to the folder.
    pub path: String,
    pub change: FileChangeKind,
    /// The old path of a renamed file.
    pub from: Option<String>,
    pub staged: bool,
}

impl From<&ChangedFile> for ChangedFileRow {
    fn from(file: &ChangedFile) -> Self {
        let (change, from) = match &file.change {
            FileChange::Added => (FileChangeKind::Added, None),
            FileChange::Modified => (FileChangeKind::Modified, None),
            FileChange::Deleted => (FileChangeKind::Deleted, None),
            FileChange::Renamed { from } => (FileChangeKind::Renamed, Some(from.clone())),
            FileChange::TypeChanged => (FileChangeKind::TypeChanged, None),
            FileChange::Untracked => (FileChangeKind::Untracked, None),
            FileChange::Conflicted => (FileChangeKind::Conflicted, None),
        };
        ChangedFileRow {
            path: file.path.clone(),
            change,
            from,
            staged: file.staged,
        }
    }
}

/// Which forge CLI opens requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ForgeName {
    /// `gh`
    GitHub,
    /// `glab`
    GitLab,
}

/// The Changes view of one chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ChangesView {
    /// The chat's worktree or the project's checkout.
    pub folder: String,
    pub in_worktree: bool,
    /// `None` for a detached HEAD.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// Conflicts first, then by path.
    pub files: Vec<ChangedFileRow>,
    /// Git's state disagrees with what Aitvaras recorded (a branch switched
    /// or rebased by hand, a worktree deleted): actions wait until the user
    /// accepts it (`accept_git_state`) or recreates the worktree.
    pub disagreement: Option<String>,
    /// Why Push isn't offered, if it isn't.
    pub push_refusal: Option<String>,
    /// The forge whose CLI can open a request, if `origin` is on one.
    pub forge: Option<ForgeName>,
}

impl From<Changes> for ChangesView {
    fn from(changes: Changes) -> Self {
        ChangesView {
            folder: changes.folder.to_string_lossy().into_owned(),
            in_worktree: changes.in_worktree,
            branch: changes.status.branch.clone(),
            upstream: changes.status.upstream.clone(),
            ahead: changes.status.ahead,
            behind: changes.status.behind,
            files: aitvaras_chat::ordered_files(&changes.status.files)
                .iter()
                .map(ChangedFileRow::from)
                .collect(),
            disagreement: changes.disagreement,
            push_refusal: changes.push_refusal,
            forge: changes.forge.map(|forge| match forge {
                ForgeKind::GitHub => ForgeName::GitHub,
                ForgeKind::GitLab => ForgeName::GitLab,
            }),
        }
    }
}

/// A pull or merge request as the preview card shows it; the user edits
/// it before opening.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct PullRequestDraft {
    pub title: String,
    pub description: String,
    pub base: String,
    pub head: String,
    pub draft: bool,
}

impl From<PullRequest> for PullRequestDraft {
    fn from(request: PullRequest) -> Self {
        PullRequestDraft {
            title: request.title,
            description: request.description,
            base: request.base,
            head: request.head,
            draft: request.draft,
        }
    }
}

impl From<PullRequestDraft> for PullRequest {
    fn from(draft: PullRequestDraft) -> Self {
        PullRequest {
            title: draft.title,
            description: draft.description,
            base: draft.base,
            head: draft.head,
            draft: draft.draft,
        }
    }
}

/// What removing a chat's worktree did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum WorktreeRemovalResult {
    /// Removed; its branch stays.
    Removed,
    /// Not removed: ask the user with this reason, then call again with
    /// `confirmed`.
    NeedsConfirmation { reason: String },
}

impl From<WorktreeRemoval> for WorktreeRemovalResult {
    fn from(removal: WorktreeRemoval) -> Self {
        match removal {
            WorktreeRemoval::Removed => WorktreeRemovalResult::Removed,
            WorktreeRemoval::NeedsConfirmation(reason) => {
                WorktreeRemovalResult::NeedsConfirmation { reason }
            }
        }
    }
}

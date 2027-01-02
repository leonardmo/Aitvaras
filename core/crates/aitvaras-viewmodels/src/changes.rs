//! The Changes view and chat worktrees as apps see them (chat.md, "Git,
//! worktrees, forge"). Git's state isn't stored, so these are answers to a
//! request, not a subscription: the app asks again when a turn ends or the
//! view opens.

use aitvaras_chat::git::{ChangedFile, FileChange, ForgeKind, PullRequest};
use std::fmt;
use std::sync::Arc;

use aitvaras_chat::{Changes, ChatService, WorktreeRemoval};
use aitvaras_model::{ChatId, Tool, ToolDefinition, ToolError, ToolOutput};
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
    /// Changed files that `files` leaves out: another device sends only as
    /// many as one message takes. Commit takes them too, Discard doesn't.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = 0))]
    pub more_files: u32,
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
            more_files: 0,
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

/// Brings a chat's worktree and what Aitvaras recorded together again, when
/// the user asks for it on another device.
pub(crate) struct WorktreeAction {
    definition: ToolDefinition,
    chats: Arc<ChatService>,
    chat: ChatId,
    recreate: bool,
}

impl WorktreeAction {
    /// `recreate` the one that is gone, or accept the branch it is on.
    pub(crate) fn new(chats: Arc<ChatService>, chat: ChatId, recreate: bool) -> Self {
        let (name, title) = if recreate {
            (
                "git.recreate_worktree",
                "Recreate a chat's worktree from its branch",
            )
        } else {
            ("git.accept_state", "Use the branch a chat's worktree is on")
        };
        WorktreeAction {
            definition: crate::mcp_sign_in::user_action(name, title),
            chats,
            chat,
            recreate,
        }
    }
}

impl fmt::Debug for WorktreeAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorktreeAction").finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Tool for WorktreeAction {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &serde_json::Value) -> String {
        self.definition.title.clone()
    }

    async fn run(&self, _input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let done = if self.recreate {
            self.chats.recreate_worktree(self.chat).await
        } else {
            self.chats.accept_git_state(self.chat).await
        };
        done.map_err(|error| ToolError::Failed(error.to_string()))?;
        Ok(ToolOutput {
            summary: self.definition.title.clone(),
            detail: None,
        })
    }
}

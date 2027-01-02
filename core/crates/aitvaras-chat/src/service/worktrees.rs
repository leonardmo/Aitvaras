//! Chat worktrees (chat.md, "Git, worktrees, forge"): starting a chat in
//! its own worktree, the registry against git's state, recreating a gone
//! worktree, and removing one when the chat is archived.

use std::path::{Path, PathBuf};

use aitvaras_model::{ChatId, ProjectId, StorageMode};
use aitvaras_store::restricted::HIDDEN_TITLE;
use aitvaras_store::worktrees::{self, WorktreeRecord};
use aitvaras_store::{StoreError, chats, ops};

use super::{ChatError, ChatService, Session, lock, real_folder};
use crate::git::{GitError, Included, Repo, canonical};

/// Branches of chat worktrees: `aitvaras/chat-<short id>`.
pub const BRANCH_PREFIX: &str = "aitvaras/chat-";

impl From<GitError> for ChatError {
    fn from(error: GitError) -> Self {
        ChatError::Invalid(error.to_string())
    }
}

/// Local activity. Absolute worktree paths never travel with presence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningChat {
    pub chat: ChatId,
    pub title: String,
    pub files: Vec<String>,
    pub truncated: bool,
    /// Its worktree, or `None` when it works in the project's checkout.
    pub worktree: Option<String>,
    pub branch: Option<String>,
    /// Its title, branch and files are left out: a restricted chat, for
    /// every agent (local-models.md).
    pub restricted: bool,
}

/// What removing a chat's worktree did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreeRemoval {
    /// Removed; the branch stays.
    Removed,
    /// Not removed: the user must confirm, for this reason.
    NeedsConfirmation(String),
}

/// Where git's state disagrees with the registry. The core asks before a
/// git action instead of guessing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Disagreement {
    /// The worktree's folder is gone.
    Gone,
    /// Another branch (or none) is checked out in the worktree.
    BranchSwitched {
        registered: String,
        current: Option<String>,
    },
    /// The branch no longer starts from the commit it started from: it was
    /// rebased or reset by hand.
    Rebased { base: String },
}

impl Disagreement {
    pub fn message(&self) -> String {
        match self {
            Disagreement::Gone => "This chat's worktree is gone.".into(),
            Disagreement::BranchSwitched {
                registered,
                current: Some(current),
            } => {
                format!("The worktree is on {current} now, not on the chat's branch {registered}.")
            }
            Disagreement::BranchSwitched {
                registered,
                current: None,
            } => format!(
                "The worktree has no branch checked out (detached HEAD), not the chat's branch \
                 {registered}."
            ),
            Disagreement::Rebased { base } => format!(
                "The chat's branch was rebased or reset by hand: it no longer contains the commit \
                 it started from ({}).",
                &base[..base.len().min(12)]
            ),
        }
    }
}

/// A folder name from a project name: one path component, no dots first.
fn folder_name(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_start_matches('.').trim().to_owned();
    if cleaned.is_empty() {
        "Project".into()
    } else {
        cleaned.chars().take(80).collect()
    }
}

/// The random end of the chat's ID (a UUIDv7 starts with the time, so its
/// start is shared by chats made in the same minute).
pub fn short_id(chat: ChatId) -> String {
    let simple = chat.0.simple().to_string();
    simple[simple.len() - 8..].to_owned()
}

/// The chat whose folder `chat` works in: its own, or for a review that of
/// the chat it reviews.
pub(super) fn place_of(conn: &rusqlite::Connection, chat: ChatId) -> Result<ChatId, StoreError> {
    let parent = chats::get(conn, chat)?
        .filter(|record| record.reads_only)
        .and_then(|record| record.parent);
    Ok(parent.map_or(chat, |parent| parent.chat))
}

impl ChatService {
    /// The git lock and command runner every git action of this device
    /// shares.
    pub fn git(&self) -> &std::sync::Arc<crate::git::Git> {
        &self.git
    }

    /// Where projects' worktrees go by default:
    /// `~/Aitvaras/Worktrees` (`<home>/<project>/<chat>`). Once; later calls
    /// are ignored.
    pub fn set_worktree_home(&self, path: PathBuf) {
        let _ = self.worktree_home.set(path);
    }

    fn worktree_home(&self) -> PathBuf {
        self.worktree_home
            .get()
            .cloned()
            .unwrap_or_else(|| self.workspace.join("worktrees"))
    }

    pub async fn worktree(&self, chat: ChatId) -> Result<Option<WorktreeRecord>, ChatError> {
        Ok(self
            .read(move |store| store.read(|conn| worktrees::get(conn, chat)))
            .await?)
    }

    /// The running part of the project record: every chat with a turn in
    /// progress, and where it works.
    pub async fn running_chats(&self, project: ProjectId) -> Result<Vec<RunningChat>, ChatError> {
        let mut rows = self.active_locations(project).await?;
        for row in rows.iter_mut().filter(|row| !row.restricted) {
            let session = lock(&self.sessions).get(&row.chat).cloned();
            let Some(session) = session else { continue };
            let state = session.state.lock().await;
            row.branch = lock(&session.turn_branch).clone();
            if let Some(turn) = &state.edit_turn {
                let first = (turn.first_seq - state.base - 1) as usize;
                let cwd = lock(&session.launch_root);
                if let Some(root) = cwd.as_deref() {
                    (row.files, row.truncated) =
                        turn_files(session.kind, root, &state.transcript.rows()[first..]);
                }
            }
        }
        Ok(rows)
    }

    async fn active_locations(&self, project: ProjectId) -> Result<Vec<RunningChat>, ChatError> {
        Ok(self
            .read(move |store| {
                store.read(|conn| {
                    let mut out = Vec::new();
                    for chat in chats::list(conn)? {
                        if chat.project != project || !chat.status.is_active() {
                            continue;
                        }
                        let worktree = worktrees::get(conn, chat.id)?;
                        let hidden = chat.mark.restricted;
                        out.push(RunningChat {
                            chat: chat.id,
                            title: match hidden {
                                true => HIDDEN_TITLE.into(),
                                false => chat.title,
                            },
                            files: Vec::new(),
                            truncated: false,
                            branch: worktree
                                .as_ref()
                                .filter(|_| !hidden)
                                .map(|w| w.branch.clone()),
                            restricted: hidden,
                            worktree: worktree.map(|w| w.path),
                        });
                    }
                    Ok(out)
                })
            })
            .await?)
    }

    /// Whether a chat is running in the project's own checkout, so a new
    /// chat should start in a worktree (the composer's default). Only git
    /// projects have worktrees.
    pub async fn suggests_worktree(&self, project: ProjectId) -> Result<bool, ChatError> {
        if !self.is_git_project(project).await? {
            return Ok(false);
        }
        Ok(self
            .active_locations(project)
            .await?
            .iter()
            .any(|c| c.worktree.is_none()))
    }

    async fn is_git_project(&self, project: ProjectId) -> Result<bool, ChatError> {
        let settings = self
            .read(move |store| store.read(|conn| ops::project_settings(conn, project)))
            .await?;
        Ok(settings.storage == StorageMode::Git)
    }

    /// The project's main checkout on this device.
    async fn checkout(&self, project: ProjectId) -> Result<PathBuf, ChatError> {
        if !self.is_git_project(project).await? {
            return Err(ChatError::Invalid(
                "Worktrees exist only in projects whose files are in git.".into(),
            ));
        }
        self.folder(project).await.map_err(ChatError::Invalid)
    }

    /// Where the project's worktrees go on this device.
    async fn worktree_root(&self, project: ProjectId) -> Result<PathBuf, ChatError> {
        let (chosen, found) = self
            .read(move |store| {
                store.read(|conn| {
                    Ok((
                        worktrees::root(conn, project)?,
                        ops::get_project(conn, project)?,
                    ))
                })
            })
            .await?;
        if let Some(chosen) = chosen {
            return Ok(PathBuf::from(chosen));
        }
        let project = found.ok_or(ChatError::NotFound("project"))?;
        Ok(self.worktree_home().join(folder_name(&project.name)))
    }

    /// Sets (or resets) where the project's worktrees go on this device.
    pub async fn set_worktree_root(
        &self,
        project: ProjectId,
        path: Option<String>,
    ) -> Result<(), ChatError> {
        if let Some(path) = &path
            && !Path::new(path).is_absolute()
        {
            return Err(ChatError::Invalid("Choose an absolute folder.".into()));
        }
        self.store
            .write(move |ctx| worktrees::set_root(ctx, project, path.as_deref()))
            .await?;
        Ok(())
    }

    /// Creates the chat's worktree: a new branch from the checkout's
    /// current branch at its latest commit, plus what `.worktreeinclude`
    /// lists. The caller registers it with the chat.
    pub(super) async fn create_worktree(
        &self,
        chat: ChatId,
        project: ProjectId,
    ) -> Result<(WorktreeRecord, Included), ChatError> {
        let checkout = self.checkout(project).await?;
        let root = self.worktree_root(project).await?;
        let repo = self.git.open_main(&checkout).await?;
        let base = repo
            .commit_of(repo.top(), "HEAD")
            .await
            .ok_or_else(|| ChatError::Invalid("The repository has no commit yet.".into()))?;
        let base_branch = repo.branch(repo.top()).await;
        let short = short_id(chat);
        let branch = format!("{BRANCH_PREFIX}{short}");
        let path = free_path(&root, &short);
        repo.add_worktree(&path, &branch, &base).await?;
        let included = match repo.copy_included(&path).await {
            Ok(included) => included,
            Err(error) => {
                let _ = repo.remove_worktree(&path, true).await;
                return Err(error.into());
            }
        };
        Ok((
            WorktreeRecord {
                chat,
                repo: repo.top().to_string_lossy().into_owned(),
                path: canonical(&path).to_string_lossy().into_owned(),
                branch,
                base,
                base_branch,
                gone: false,
                created_ms: 0,
            },
            included,
        ))
    }

    /// Takes back a worktree that never got registered.
    pub(super) async fn drop_worktree(&self, worktree: &WorktreeRecord) {
        if let Ok(repo) = self.git.open_main(Path::new(&worktree.repo)).await {
            let _ = repo.remove_worktree(Path::new(&worktree.path), true).await;
            let _ = repo
                .delete_new_branch(&worktree.branch, &worktree.base)
                .await;
        }
    }

    /// Where the chat's agent works: its worktree, or the project's folder.
    /// A worktree that is gone is marked so, and the turn doesn't start.
    pub(super) async fn chat_folder(
        &self,
        chat: ChatId,
        project: ProjectId,
    ) -> Result<PathBuf, String> {
        // A review looks at the folder of the chat it reviews.
        let chat = self
            .read(move |store| store.read(|conn| place_of(conn, chat)))
            .await
            .map_err(|e| e.to_string())?;
        let worktree = self.worktree(chat).await.map_err(|e| e.to_string())?;
        let Some(worktree) = worktree else {
            return self.folder(project).await;
        };
        let path = PathBuf::from(&worktree.path);
        if worktree.gone || !path.is_dir() {
            let _ = self
                .store
                .write(move |ctx| worktrees::set_gone(ctx, chat, true).map(|_| ()))
                .await;
            return Err(format!(
                "This chat's worktree ({}) is gone. Recreate it from its branch {} to continue.",
                worktree.path, worktree.branch
            ));
        }
        Ok(path)
    }

    /// The project's folder as the list of allowed commands names it, if the
    /// chat works in it at `cwd` or in a worktree of it.
    pub(super) async fn list_folder(&self, session: &Session, cwd: &Path) -> Option<String> {
        let folder = self.folder(session.project).await.ok()?;
        let real = real_folder(&folder).await.ok()?;
        let at = match self.worktree(session.chat).await.ok()? {
            Some(worktree) => real_folder(Path::new(&worktree.repo)).await.ok()?,
            None => cwd.to_owned(),
        };
        (at == real).then(|| real.to_string_lossy().into_owned())
    }

    /// The fact-line note for a chat in a worktree.
    pub(super) async fn worktree_note(&self, chat: ChatId) -> Option<String> {
        let worktree = self.worktree(chat).await.ok().flatten()?;
        let setup = self
            .read(move |store| store.read(|conn| worktrees::setup(conn, chat)))
            .await
            .ok()
            .flatten();
        let proposes = self
            .read(move |store| store.read(|conn| chats::get(conn, chat)))
            .await
            .ok()
            .flatten()
            .is_some_and(|record| record.proposes());
        let ready = match setup {
            Some(worktrees::SetupState::Done) => {
                "the project's setup command has run here already."
            }
            Some(worktrees::SetupState::Failed) => {
                "ignored files and dependencies are missing: the project's setup command ran \
                 here and failed. Its row in the chat shows the output to the user, not to you, \
                 so run it yourself to see why. It is the setting project.setup.command."
            }
            _ if !proposes => {
                "ignored files and dependencies are missing unless .worktreeinclude listed \
                 them, so set up what you need yourself."
            }
            _ => {
                "ignored files and dependencies are missing unless .worktreeinclude listed \
                 them, so set up what you need yourself. If every new worktree needs the same \
                 command first, propose it as the project's setting project.setup.command."
            }
        };
        Some(format!(
            "You work in a fresh git worktree of `{}` on branch `{}`: {ready} Git's own files \
             are read-only here; the user commits from the Changes view.",
            worktree.repo, worktree.branch
        ))
    }

    /// Compares the registry with `git worktree list` (at startup): a
    /// registered worktree git no longer lists, or whose folder is gone,
    /// is marked gone; one that is back is no longer.
    pub async fn reconcile_worktrees(&self) -> Result<(), ChatError> {
        let registered = self.read(|store| store.read(worktrees::list)).await?;
        let mut repos: Vec<String> = registered.iter().map(|w| w.repo.clone()).collect();
        repos.sort();
        repos.dedup();
        for repo in repos {
            // A repository git can't read right now (a volume not mounted
            // yet) says nothing about its worktrees: leave them as they are.
            // A worktree folder that is really gone still stops a turn.
            let Ok(locked) = self.git.open_main(Path::new(&repo)).await else {
                continue;
            };
            let Ok(listed) = locked.worktrees().await else {
                continue;
            };
            drop(locked);
            for worktree in registered.iter().filter(|w| w.repo == repo) {
                let path = canonical(Path::new(&worktree.path));
                let there = listed
                    .iter()
                    .any(|entry| entry.path == path && !entry.prunable);
                let chat = worktree.chat;
                self.store
                    .write(move |ctx| worktrees::set_gone(ctx, chat, !there).map(|_| ()))
                    .await?;
            }
        }
        Ok(())
    }

    /// Aitvaras worktrees of the project's repository that no chat owns
    /// (a chat that was deleted, or a database from before): listed in the
    /// project settings for cleanup, never removed on their own.
    pub async fn unowned_worktrees(&self, project: ProjectId) -> Result<Vec<PathBuf>, ChatError> {
        let checkout = self.checkout(project).await?;
        let root = canonical(&self.worktree_root(project).await?);
        let registered = self.read(|store| store.read(worktrees::list)).await?;
        let repo = self.git.open_main(&checkout).await?;
        let listed = repo.worktrees().await?;
        Ok(listed
            .into_iter()
            .skip(1)
            .filter(|entry| {
                let ours = entry
                    .branch
                    .as_deref()
                    .is_some_and(|b| b.starts_with(BRANCH_PREFIX))
                    || entry.path.starts_with(&root);
                ours && !registered
                    .iter()
                    .any(|w| canonical(Path::new(&w.path)) == entry.path)
            })
            .map(|entry| entry.path)
            .collect())
    }

    /// "Recreate from branch": a gone worktree comes back from the chat's
    /// branch, at its old place when that is free.
    pub async fn recreate_worktree(&self, chat: ChatId) -> Result<(), ChatError> {
        let worktree = self
            .worktree(chat)
            .await?
            .ok_or(ChatError::NotFound("worktree"))?;
        let old = PathBuf::from(&worktree.path);
        if !worktree.gone && old.is_dir() {
            return Ok(());
        }
        let record = self.record(chat).await?;
        let repo = self.git.open_main(Path::new(&worktree.repo)).await?;
        // Marked gone while git couldn't be read (a volume not mounted
        // yet), but git still has it, on its branch: it's back.
        if old.is_dir()
            && repo.worktrees().await?.iter().any(|entry| {
                !entry.prunable
                    && canonical(&entry.path) == canonical(&old)
                    && entry.branch.as_deref() == Some(worktree.branch.as_str())
            })
        {
            drop(repo);
            self.store
                .write(move |ctx| worktrees::set_gone(ctx, chat, false).map(|_| ()))
                .await?;
            return Ok(());
        }
        repo.forget_missing(&old).await;
        let path = if std::fs::read_dir(&old).is_ok_and(|mut e| e.next().is_some()) {
            free_path(old.parent().unwrap_or(Path::new("/")), &short_id(record.id))
        } else {
            old
        };
        repo.add_worktree_for(&path, &worktree.branch).await?;
        let _ = repo.copy_included(&path).await;
        drop(repo);
        let stored = canonical(&path).to_string_lossy().into_owned();
        self.store
            .write(move |ctx| worktrees::set_path(ctx, chat, &stored))
            .await?;
        self.relaunch_in_place(chat).await;
        Ok(())
    }

    /// The chat's idle agent was launched in a folder that changed (its
    /// worktree recreated, removed or on another branch now): it stops, and
    /// the next turn launches it where the chat works now.
    pub(super) async fn relaunch_in_place(&self, chat: ChatId) {
        loop {
            let Some(session) = super::lock(&self.sessions).get(&chat).cloned() else {
                return;
            };
            let _sending = session.sending.lock().await;
            // Replaced while this waited: then the one that replaced it.
            if self.is_current(&session) {
                let _launching = session.launching.lock().await;
                self.detach(&session).await;
                return;
            }
        }
    }

    /// Where git's state disagrees with the chat's registry entry, if it
    /// does. Chats without a worktree have nothing registered.
    pub async fn disagreement(&self, chat: ChatId) -> Result<Option<Disagreement>, ChatError> {
        let Some(worktree) = self.worktree(chat).await? else {
            return Ok(None);
        };
        let path = PathBuf::from(&worktree.path);
        if worktree.gone || !path.is_dir() {
            return Ok(Some(Disagreement::Gone));
        }
        let repo = self.git.open(&path).await?;
        Ok(disagreement_in(&repo, &path, &worktree).await)
    }

    /// The user accepts git's state: the registry follows the branch that
    /// is checked out and where it starts now.
    pub async fn accept_git_state(&self, chat: ChatId) -> Result<(), ChatError> {
        let worktree = self
            .worktree(chat)
            .await?
            .ok_or(ChatError::NotFound("worktree"))?;
        let path = PathBuf::from(&worktree.path);
        let repo = self.git.open(&path).await?;
        let branch = match disagreement_in(&repo, &path, &worktree).await {
            None => return Ok(()),
            Some(Disagreement::Gone) => {
                return Err(ChatError::Invalid(
                    "The worktree is gone. Recreate it from its branch first.".into(),
                ));
            }
            Some(Disagreement::BranchSwitched { current: None, .. }) => {
                return Err(ChatError::Invalid(
                    "Check a branch out in the worktree first.".into(),
                ));
            }
            Some(Disagreement::BranchSwitched {
                current: Some(current),
                ..
            }) => current,
            Some(Disagreement::Rebased { .. }) => worktree.branch.clone(),
        };
        let head = repo
            .commit_of(&path, "HEAD")
            .await
            .ok_or_else(|| ChatError::Invalid("The worktree has no commit.".into()))?;
        let from = worktree
            .base_branch
            .clone()
            .unwrap_or_else(|| "HEAD".into());
        let base = repo.merge_base(&path, &head, &from).await.unwrap_or(head);
        drop(repo);
        self.store
            .write(move |ctx| worktrees::update_branch(ctx, chat, &branch, &base))
            .await?;
        self.relaunch_in_place(chat).await;
        Ok(())
    }

    /// Removes the chat's worktree (when the chat is archived). Only a
    /// clean worktree whose branch is merged or pushed goes without asking;
    /// otherwise the answer says why, and `confirmed` removes it anyway.
    /// The branch always stays.
    pub async fn remove_worktree(
        &self,
        chat: ChatId,
        confirmed: bool,
    ) -> Result<WorktreeRemoval, ChatError> {
        let removal = self.remove_worktree_files(chat, confirmed, false).await?;
        if removal == WorktreeRemoval::Removed {
            self.relaunch_in_place(chat).await;
        }
        Ok(removal)
    }

    /// The caller already stopped the CLI and holds the chat's turn and
    /// launch locks. Never force removal or guess about a changed branch.
    pub(super) async fn remove_archived_worktree(&self, chat: ChatId) -> Result<(), ChatError> {
        if self.worktree(chat).await?.is_some() {
            self.remove_worktree_files(chat, false, true).await?;
        }
        Ok(())
    }

    async fn remove_worktree_files(
        &self,
        chat: ChatId,
        confirmed: bool,
        archiving: bool,
    ) -> Result<WorktreeRemoval, ChatError> {
        let worktree = self
            .worktree(chat)
            .await?
            .ok_or(ChatError::NotFound("worktree"))?;
        let record = self.record(chat).await?;
        if record.status.is_active() {
            return Err(ChatError::Busy);
        }
        self.no_review_runs(chat).await?;
        let path = PathBuf::from(&worktree.path);
        let repo = self.git.open_main(Path::new(&worktree.repo)).await;
        if !path.is_dir() {
            if let Ok(repo) = &repo {
                repo.forget_missing(&path).await;
            }
            drop(repo);
            self.forget_worktree(chat).await?;
            return Ok(WorktreeRemoval::Removed);
        }
        let repo = repo?;
        if archiving && disagreement_in(&repo, &path, &worktree).await.is_some() {
            return Ok(WorktreeRemoval::NeedsConfirmation(
                "The worktree no longer matches the chat's registered branch.".into(),
            ));
        }
        let status = repo.status(&path).await?;
        let state = repo.branch_state(&worktree.branch).await.ok();
        let ignored = repo.ignored_of_its_own(&path, 4).await?;
        let mut reasons = Vec::new();
        if !status.is_clean() {
            reasons.push(format!(
                "it has {} uncommitted change{} that would be lost",
                status.files.len(),
                if status.files.len() == 1 { "" } else { "s" }
            ));
        }
        if !ignored.is_empty() {
            reasons.push(format!(
                "it has ignored files only it has, which would be deleted ({}{})",
                ignored
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
                if ignored.len() > 3 { ", …" } else { "" }
            ));
        }
        if !state.is_some_and(|s| s.pushed || s.merged) {
            reasons.push(format!(
                "its branch {} isn't merged or pushed (the branch stays)",
                worktree.branch
            ));
        }
        if !reasons.is_empty() && !confirmed {
            return Ok(WorktreeRemoval::NeedsConfirmation(format!(
                "Remove this chat's worktree? {}.",
                capitalize(&reasons.join(", and "))
            )));
        }
        repo.remove_worktree(&path, !status.is_clean()).await?;
        drop(repo);
        self.forget_worktree(chat).await?;
        Ok(WorktreeRemoval::Removed)
    }

    /// A chat arriving by Move into a checkout where another chat works:
    /// it gets a worktree for its (already received) `branch`, the WIP
    /// commit undone there when `wip`, and a registry entry.
    pub async fn adopt_worktree(
        &self,
        chat: ChatId,
        project: ProjectId,
        branch: &str,
        wip: bool,
    ) -> Result<WorktreeRecord, ChatError> {
        // One worktree per chat: refuse before making one git would keep.
        if self.worktree(chat).await?.is_some() {
            return Err(ChatError::Invalid(
                "This chat has a worktree here already.".into(),
            ));
        }
        let checkout = self.checkout(project).await?;
        let root = self.worktree_root(project).await?;
        let repo = self.git.open_main(&checkout).await?;
        let path = free_path(&root, &short_id(chat));
        repo.add_worktree_for(&path, branch).await?;
        if wip && let Err(error) = repo.uncommit_last(&path).await {
            let _ = repo.remove_worktree(&path, true).await;
            return Err(error.into());
        }
        let _ = repo.copy_included(&path).await;
        let tip = repo
            .commit_of(&path, "HEAD")
            .await
            .ok_or_else(|| ChatError::Invalid("The branch has no commit.".into()))?;
        let base = match repo.commit_of(repo.top(), "HEAD").await {
            Some(head) => repo.merge_base(&path, &tip, &head).await.unwrap_or(tip),
            None => tip,
        };
        let worktree = WorktreeRecord {
            chat,
            repo: repo.top().to_string_lossy().into_owned(),
            path: canonical(&path).to_string_lossy().into_owned(),
            branch: branch.to_owned(),
            base,
            base_branch: repo.branch(repo.top()).await,
            gone: false,
            created_ms: 0,
        };
        drop(repo);
        let stored = worktree.clone();
        self.store
            .write(move |ctx| worktrees::insert(ctx, &stored))
            .await?;
        Ok(worktree)
    }

    /// After a Move committed on this, its source: the chat's worktree is
    /// removed (its work went along as the Move's WIP commit) and
    /// forgotten. The branch stays. A worktree with ignored files only it
    /// has (they never move) stays where it is, listed among the
    /// worktrees no chat owns, so nothing is deleted without asking.
    pub(super) async fn release_moved_worktree(&self, chat: ChatId) {
        let Ok(Some(worktree)) = self.worktree(chat).await else {
            return;
        };
        if let Ok(repo) = self.git.open_main(Path::new(&worktree.repo)).await {
            let path = Path::new(&worktree.path);
            if path.is_dir() {
                let keep = !repo
                    .ignored_of_its_own(path, 1)
                    .await
                    .is_ok_and(|own| own.is_empty());
                if !keep {
                    let _ = repo.remove_worktree(path, true).await;
                }
            } else {
                repo.forget_missing(path).await;
            }
        }
        let _ = self.forget_worktree(chat).await;
    }

    pub(super) async fn forget_worktree(&self, chat: ChatId) -> Result<(), StoreError> {
        self.store
            .write(move |ctx| worktrees::remove(ctx, chat).map(|_| ()))
            .await
    }
}

async fn disagreement_in(
    repo: &Repo,
    path: &Path,
    worktree: &WorktreeRecord,
) -> Option<Disagreement> {
    let current = repo.branch(path).await;
    if current.as_deref() != Some(worktree.branch.as_str()) {
        return Some(Disagreement::BranchSwitched {
            registered: worktree.branch.clone(),
            current,
        });
    }
    if !repo.is_ancestor(path, &worktree.base, "HEAD").await {
        return Some(Disagreement::Rebased {
            base: worktree.base.clone(),
        });
    }
    None
}

/// `root/<name>`, or `root/<name>-2`… when that is taken.
fn free_path(root: &Path, name: &str) -> PathBuf {
    let first = root.join(name);
    if std::fs::symlink_metadata(&first).is_err() {
        return first;
    }
    (2..1000)
        .map(|n| root.join(format!("{name}-{n}")))
        .find(|p| std::fs::symlink_metadata(p).is_err())
        .unwrap_or(first)
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

pub(super) fn edit_files(
    kind: aitvaras_agents::AgentKind,
    root: &Path,
    name: &str,
    input: &serde_json::Value,
) -> Vec<String> {
    let paths = if kind == aitvaras_agents::AgentKind::Codex && name == "edit" {
        // Keep each rename together even when the file budget runs out.
        let mut paths = Vec::new();
        for change in input["changes"].as_array().into_iter().flatten() {
            paths.extend(change["path"].as_str());
            for key in ["movePath", "move_path"] {
                paths.extend(change[key].as_str());
                paths.extend(change["kind"][key].as_str());
            }
        }
        paths
    } else {
        crate::bridge::edited_paths(kind, name, input)
    };
    paths
        .into_iter()
        .filter_map(|path| relative_file(root, path))
        .collect()
}

pub(super) fn relative_file(root: &Path, path: &str) -> Option<String> {
    let path = Path::new(path);
    let relative = if path.is_absolute() {
        let Ok(p) = path.strip_prefix(root) else {
            return None;
        };
        p
    } else {
        path
    };
    if relative
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    let clean: PathBuf = relative
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .collect();
    let file = clean.to_str()?;

    (!file.is_empty() && !file.chars().any(char::is_control)).then(|| file.to_owned())
}

/// Reuse the turn's own rows so retries, failed edits and a new turn on
/// the same CLI session cannot leave behind a stale set of changed files.
fn turn_files(
    kind: aitvaras_agents::AgentKind,
    root: &Path,
    rows: &[aitvaras_agents::transcript::Row],
) -> (Vec<String>, bool) {
    use aitvaras_agents::transcript::{Row, ToolState};
    let mut files = std::collections::BTreeSet::new();
    let mut bytes = 0;
    let mut truncated = false;
    for row in rows {
        let Row::Tool {
            name,
            input,
            state: ToolState::Succeeded,
            ..
        } = row
        else {
            continue;
        };
        for file in edit_files(kind, root, name, input) {
            if files.contains(&file) {
                continue;
            }
            if files.len() == 64 || file.len() > 1024 || bytes + file.len() > 4096 {
                truncated = true;
                continue;
            }
            bytes += file.len();
            files.insert(file.to_owned());
        }
    }
    (files.into_iter().collect(), truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_renames_and_bounded_turn_files() {
        use aitvaras_agents::{
            AgentKind,
            transcript::{Row, ToolState},
        };
        let mut changes =
            vec![serde_json::json!({"path":"/work/old", "kind":{"move_path":"/work/new"}})];
        changes.extend((0..64).map(|i| serde_json::json!({"path": format!("file-{i}")})));
        let row = Row::Tool {
            call: "edit-1".into(),
            name: "edit".into(),
            input: serde_json::json!({"changes":changes}),
            output: String::new(),
            state: ToolState::Succeeded,
            warnings: Vec::new(),
            flagged: None,
        };
        let (files, truncated) = turn_files(AgentKind::Codex, Path::new("/work"), &[row]);
        assert!(truncated);
        assert_eq!(files.len(), 64);
        assert!(files.iter().any(|p| p == "old"));
        assert!(files.iter().any(|p| p == "new"));
    }

    #[test]
    fn project_names_become_one_folder() {
        assert_eq!(folder_name("Thesis"), "Thesis");
        assert_eq!(folder_name("../../etc"), "-..-etc");
        assert_eq!(folder_name(" .. "), "Project");
        assert_eq!(folder_name("a/b"), "a-b");
    }

    #[test]
    fn short_ids_take_the_random_end() {
        let a = ChatId(uuid::Uuid::from_u128(
            0x0190_0000_0000_7000_8000_0000_dead_beef,
        ));
        assert_eq!(short_id(a), "deadbeef");
    }
}

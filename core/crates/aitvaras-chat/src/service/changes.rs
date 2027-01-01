//! The Changes view (chat.md, "Git, worktrees, forge"): status and diffs
//! of the folder a chat works in, and Commit, Discard, Push and pull or
//! merge requests as policy calls (D14).
//!
//! - Commit is a reversible write; Discard, Push and opening a request
//!   always ask, with a card that says exactly what happens.
//! - A chat with a worktree only ever pushes its own branch.
//! - Before each action the core reads git's state again. Where it
//!   disagrees with the registry the action is refused until the user
//!   accepts git's state ([`ChatService::accept_git_state`]); the tool
//!   checks the branch once more when it runs, after the card.

use aitvaras_contain::Caught;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use aitvaras_model::{
    ChatId, InvocationId, Mode, ProjectId, Provenance, Risk, Tool, ToolDefinition, ToolError,
    ToolOutput, Trigger,
};
use aitvaras_policy::{CallResult, ToolCall};
use aitvaras_store::{Store, chats, ops, worktrees};
use async_trait::async_trait;
use serde::Deserialize;

use super::{ChatError, ChatService, LaunchFolders};
use crate::git::{ChangedFile, Forge, ForgeKind, Git, GitError, HookPolicy, PullRequest, Status};

pub const COMMIT_TOOL: &str = "git.commit";
pub const DISCARD_TOOL: &str = "git.discard";
pub const PUSH_TOOL: &str = "git.push";
pub const PULL_REQUEST_TOOL: &str = "git.pull_request";

/// Commit subjects a request's description lists at most.
const MAX_SUBJECTS: usize = 30;

/// What the Changes view shows for a chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changes {
    /// The folder: the chat's worktree or the project's checkout.
    pub folder: PathBuf,
    pub in_worktree: bool,
    pub status: Status,
    /// Where git's state disagrees with the registry; actions wait until
    /// the user accepts it.
    pub disagreement: Option<String>,
    /// Why Push isn't offered, if it isn't.
    pub push_refusal: Option<String>,
    /// The forge `origin` is on, when its CLI can open requests.
    pub forge: Option<ForgeKind>,
}

/// Where a chat's changes are.
#[derive(Clone, Debug)]
struct Target {
    project: ProjectId,
    dir: PathBuf,
    /// The chat's own branch, when it has a worktree.
    own_branch: Option<String>,
    base_branch: Option<String>,
}

async fn target(store: &Store, chat: ChatId) -> Result<Target, String> {
    let store = store.clone();
    let found = tokio::task::spawn_blocking(move || {
        store.read(|conn| {
            let record = chats::get(conn, chat)?;
            let Some(record) = record else {
                return Ok(None);
            };
            let worktree = worktrees::get(conn, chat)?;
            let folder = chats::folder(conn, record.project)?;
            let storage = ops::project_settings(conn, record.project)?.storage;
            Ok(Some((record.project, worktree, folder, storage)))
        })
    })
    .await
    .map_err(|e| Caught::from(e).to_string())?
    .map_err(|e| e.to_string())?;
    let Some((project, worktree, folder, storage)) = found else {
        return Err("There's no such chat.".into());
    };
    if let Some(worktree) = worktree {
        return Ok(Target {
            project,
            dir: PathBuf::from(worktree.path),
            own_branch: Some(worktree.branch),
            base_branch: worktree.base_branch,
        });
    }
    if storage != aitvaras_model::StorageMode::Git {
        return Err("Changes are shown for projects whose files are in git.".into());
    }
    let folder = folder.ok_or("This project has no folder on this device.")?;
    Ok(Target {
        project,
        dir: PathBuf::from(folder),
        own_branch: None,
        base_branch: None,
    })
}

/// Where the chat works, and its own branch when it has a worktree.
pub(crate) async fn own_branch(
    store: &Store,
    chat: ChatId,
) -> Result<(PathBuf, Option<String>), String> {
    let target = target(store, chat).await?;
    Ok((target.dir, target.own_branch))
}

/// Writable project folders and worktrees, including earlier chat launches.
pub(super) async fn hook_roots(
    store: &Store,
    launch_folders: &BTreeSet<PathBuf>,
) -> Option<Vec<PathBuf>> {
    let store = store.clone();
    let mut roots: Vec<PathBuf> = tokio::task::spawn_blocking(move || {
        store.read(|conn| {
            let projects = chats::folders(conn)?.into_iter().map(|(_, path)| path);
            let trees = worktrees::list(conn)?.into_iter().map(|tree| tree.path);
            Ok(projects.chain(trees).map(PathBuf::from).collect())
        })
    })
    .await
    .ok()?
    .ok()?;
    roots.extend(launch_folders.iter().cloned());
    Some(roots)
}

fn hooks_note(policy: &HookPolicy) -> String {
    match policy {
        HookPolicy::Run(_) => String::new(),
        HookPolicy::Skip(path) => format!(
            " without the hooks in {}, which agents can change",
            path.display()
        ),
        HookPolicy::Unknown | HookPolicy::Unverified => {
            " without hooks because their location couldn't be verified".into()
        }
    }
}

fn chat_of(input: &serde_json::Value) -> Result<ChatId, ToolError> {
    input
        .get("chat")
        .and_then(|c| c.as_str())
        .and_then(|c| c.parse::<uuid::Uuid>().ok())
        .map(ChatId)
        .ok_or_else(|| ToolError::InvalidInput("chat".into()))
}

fn failed(error: impl std::fmt::Display) -> ToolError {
    ToolError::Failed(error.to_string())
}

/// One line of user text for a card: no control characters, at most
/// `max` characters.
fn clean(text: &str, max: usize) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect()
}

/// The four Changes tools. They hold the service's git locks and the
/// forge, never the service itself.
#[derive(Debug)]
pub(super) struct ChangesTool {
    definition: ToolDefinition,
    store: Store,
    git: Arc<Git>,
    forge: Arc<Mutex<Forge>>,
    launch_folders: LaunchFolders,
}

fn definition(name: &str, title: &str, description: &str, risk: Risk) -> ToolDefinition {
    ToolDefinition {
        name: name.to_owned(),
        title: title.to_owned(),
        description: description.to_owned(),
        risk,
        input_schema: serde_json::json!({"type": "object"}),
        annotations: None,
        // Only Commit can be granted; Discard, Push and requests always
        // show their card.
        always_asks: risk == Risk::Confirmable,
    }
}

pub(super) fn definitions() -> [ToolDefinition; 4] {
    [
        definition(
            COMMIT_TOOL,
            "Commit changes",
            "Commits a chat's changes with the user's git identity and hooks.",
            Risk::ReversibleWrite,
        ),
        definition(
            DISCARD_TOOL,
            "Discard changes",
            "Throws away uncommitted changes in a chat's folder. They can't be brought back.",
            Risk::Confirmable,
        ),
        definition(
            PUSH_TOOL,
            "Push a branch",
            "Sends a branch to origin under the same name, never with force and never the \
             default branch.",
            Risk::Confirmable,
        ),
        definition(
            PULL_REQUEST_TOOL,
            "Open a pull request",
            "Opens a pull or merge request with the installed gh or glab and its own login.",
            Risk::Confirmable,
        ),
    ]
}

pub(super) fn tools(
    store: &Store,
    git: &Arc<Git>,
    forge: &Arc<Mutex<Forge>>,
    launch_folders: &LaunchFolders,
) -> Vec<Arc<dyn Tool>> {
    definitions()
        .into_iter()
        .map(|definition| {
            Arc::new(ChangesTool {
                definition,
                store: store.clone(),
                git: Arc::clone(git),
                forge: Arc::clone(forge),
                launch_folders: Arc::clone(launch_folders),
            }) as Arc<dyn Tool>
        })
        .collect()
}

#[derive(Deserialize)]
struct CommitInput {
    branch: Option<String>,
    message: String,
    #[serde(default)]
    paths: Vec<String>,
}

#[derive(Deserialize)]
struct DiscardInput {
    folder: String,
    #[serde(default)]
    paths: Vec<String>,
}

#[derive(Deserialize)]
struct PushInput {
    branch: String,
}

#[derive(Deserialize)]
struct RequestInput {
    forge: String,
    title: String,
    description: String,
    base: String,
    head: String,
    draft: bool,
}

impl ChangesTool {
    /// The branch checked out in the chat's folder must still be the one
    /// the user saw.
    async fn check_branch(
        &self,
        repo: &crate::git::Repo,
        dir: &Path,
        expected: Option<&str>,
    ) -> Result<(), ToolError> {
        let current = repo.branch(dir).await;
        if current.as_deref() != expected {
            return Err(ToolError::Failed(format!(
                "The branch changed since you looked: it's {} now. Look at the changes again.",
                current.as_deref().unwrap_or("a detached HEAD")
            )));
        }
        Ok(())
    }
}

#[async_trait]
impl Tool for ChangesTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &serde_json::Value) -> String {
        let text = |key: &str, max: usize| {
            input
                .get(key)
                .and_then(|v| v.as_str())
                .map(|t| clean(t, max))
                .unwrap_or_default()
        };
        let count = input
            .get("paths")
            .and_then(|p| p.as_array())
            .map_or(0, Vec::len);
        let which = |verb: &str| {
            if count == 0 {
                format!("{verb} every uncommitted change")
            } else {
                format!("{verb} {count} file{}", if count == 1 { "" } else { "s" })
            }
        };
        match self.definition.name.as_str() {
            COMMIT_TOOL => format!("{}: “{}”", which("Commit"), text("message", 80)),
            DISCARD_TOOL => format!("{} in {}", which("Discard"), text("folder", 120)),
            PUSH_TOOL => format!("Push {} to origin", text("branch", 120)),
            _ => format!(
                "Open a {}request “{}” from {} into {}",
                if input.get("draft").and_then(|d| d.as_bool()) == Some(true) {
                    "draft "
                } else {
                    ""
                },
                text("title", 120),
                text("head", 120),
                text("base", 120)
            ),
        }
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let chat = chat_of(&input)?;
        let target = target(&self.store, chat).await.map_err(ToolError::Failed)?;
        let repo = self.git.open(&target.dir).await.map_err(failed)?;
        let dir = target.dir.as_path();
        match self.definition.name.as_str() {
            COMMIT_TOOL => {
                let input: CommitInput = serde_json::from_value(input)
                    .map_err(|e| ToolError::InvalidInput(e.to_string()))?;
                self.check_branch(&repo, dir, input.branch.as_deref())
                    .await?;
                // A new launch must not gain write access before Git
                // finishes running hooks checked against these paths.
                let launch_folders = self.launch_folders.read().await;
                let roots = hook_roots(&self.store, &launch_folders).await;
                let (commit, hooks) = repo
                    .commit(dir, &input.message, &input.paths, roots.as_deref())
                    .await
                    .map_err(failed)?;
                drop(launch_folders);
                Ok(ToolOutput {
                    summary: format!(
                        "Committed {}{}",
                        &commit[..commit.len().min(12)],
                        hooks_note(&hooks)
                    ),
                    detail: Some(commit),
                })
            }
            DISCARD_TOOL => {
                let input: DiscardInput = serde_json::from_value(input)
                    .map_err(|e| ToolError::InvalidInput(e.to_string()))?;
                // The worktree may have gone while the card waited, and the
                // project's own folder has files of the same names.
                if dir.to_string_lossy() != input.folder {
                    return Err(ToolError::Failed(
                        "This chat works in another folder now, so nothing was discarded.".into(),
                    ));
                }
                repo.discard(dir, &input.paths).await.map_err(failed)?;
                Ok(ToolOutput {
                    summary: "Discarded the changes".into(),
                    detail: None,
                })
            }
            PUSH_TOOL => {
                let input: PushInput = serde_json::from_value(input)
                    .map_err(|e| ToolError::InvalidInput(e.to_string()))?;
                if let Some(own) = &target.own_branch
                    && own != &input.branch
                {
                    return Err(ToolError::Failed(format!(
                        "This chat only pushes its own branch {own}."
                    )));
                }
                let launch_folders = self.launch_folders.read().await;
                let roots = hook_roots(&self.store, &launch_folders).await;
                let (report, hooks) = repo
                    .push(dir, &input.branch, roots.as_deref())
                    .await
                    .map_err(failed)?;
                drop(launch_folders);
                Ok(ToolOutput {
                    summary: format!("Pushed {}{}", input.branch, hooks_note(&hooks)),
                    detail: Some(report),
                })
            }
            _ => {
                let input: RequestInput = serde_json::from_value(input)
                    .map_err(|e| ToolError::InvalidInput(e.to_string()))?;
                let kind = match input.forge.as_str() {
                    "github" => ForgeKind::GitHub,
                    "gitlab" => ForgeKind::GitLab,
                    _ => return Err(ToolError::InvalidInput("forge".into())),
                };
                self.check_branch(&repo, dir, Some(&input.head)).await?;
                drop(repo);
                let forge = self
                    .forge
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                let url = forge
                    .create(
                        kind,
                        dir,
                        &PullRequest {
                            title: input.title,
                            description: input.description,
                            base: input.base,
                            head: input.head,
                            draft: input.draft,
                        },
                    )
                    .await
                    .map_err(failed)?;
                Ok(ToolOutput {
                    summary: format!("Opened {url}"),
                    detail: Some(url),
                })
            }
        }
    }
}

impl ChatService {
    /// Points the forge CLIs elsewhere (tests use fakes).
    pub fn set_forge(&self, forge: Forge) {
        *self.forge.lock().unwrap_or_else(PoisonError::into_inner) = forge;
    }

    fn forge(&self) -> Forge {
        self.forge
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    async fn target(&self, chat: ChatId) -> Result<Target, ChatError> {
        target(&self.store, chat).await.map_err(ChatError::Invalid)
    }

    /// The Changes view of a chat: status of its worktree or the project's
    /// checkout.
    pub async fn changes(&self, chat: ChatId) -> Result<Changes, ChatError> {
        let target = self.target(chat).await?;
        let disagreement = self.disagreement(chat).await?.map(|d| d.message());
        if disagreement.is_some() && !target.dir.is_dir() {
            return Ok(Changes {
                folder: target.dir,
                in_worktree: true,
                status: Status::default(),
                disagreement,
                push_refusal: Some("The worktree is gone.".into()),
                forge: None,
            });
        }
        let repo = self.git.open(&target.dir).await?;
        let status = repo.status(&target.dir).await?;
        let push_refusal = match &status.branch {
            None => Some("No branch is checked out (detached HEAD).".to_owned()),
            Some(branch) if repo.protected_branches(&target.dir).await.contains(branch) => Some(
                format!("{branch} is the default branch; Aitvaras never pushes it."),
            ),
            Some(branch)
                if target
                    .own_branch
                    .as_deref()
                    .is_some_and(|own| own != branch) =>
            {
                Some("This chat only pushes its own branch.".to_owned())
            }
            Some(_) => None,
        };
        let forge = self.forge().kind(&repo, &target.dir).await;
        Ok(Changes {
            folder: target.dir.clone(),
            in_worktree: target.own_branch.is_some(),
            status,
            disagreement,
            push_refusal,
            forge,
        })
    }

    /// One file's diff in the chat's folder.
    pub async fn diff(&self, chat: ChatId, path: &str) -> Result<String, ChatError> {
        let target = self.target(chat).await?;
        let repo = self.git.open(&target.dir).await?;
        Ok(repo.diff(&target.dir, path).await?)
    }

    /// Refuses while git disagrees with the registry.
    async fn agreed(&self, chat: ChatId) -> Result<(), ChatError> {
        match self.disagreement(chat).await? {
            Some(disagreement) => Err(ChatError::GitState(disagreement.message())),
            None => Ok(()),
        }
    }

    async fn call(
        &self,
        chat: ChatId,
        project: ProjectId,
        tool: &str,
        input: serde_json::Value,
        asked: Option<String>,
    ) -> Result<ToolOutput, ChatError> {
        let call = ToolCall {
            tool: tool.to_owned(),
            input,
            project: Some(project),
            provenance: Provenance {
                chat: Some(chat),
                input: asked,
                trigger: Trigger::User,
                ..Provenance::default()
            },
            chat_mode: false,
            mode: Mode::Auto,
        };
        let invocation = InvocationId::new(self.store.ids().as_ref());
        match self.engine.invoke(invocation, call).await {
            Ok(CallResult::Succeeded(output)) => Ok(output),
            Ok(other) => Err(ChatError::Invalid(other.message_for_agent())),
            Err(error) => Err(ChatError::Invalid(error.to_string())),
        }
    }

    /// Commits the chat's changes (all of them when `paths` is empty) on
    /// the branch checked out now. Returns the commit.
    pub async fn commit(
        &self,
        chat: ChatId,
        message: &str,
        paths: Vec<String>,
    ) -> Result<String, ChatError> {
        self.commit_for(chat, message, paths, None).await
    }

    /// The same; `asked` says for the activity log which other device wants
    /// it, here and below.
    pub async fn commit_for(
        &self,
        chat: ChatId,
        message: &str,
        paths: Vec<String>,
        asked: Option<String>,
    ) -> Result<String, ChatError> {
        self.agreed(chat).await?;
        let target = self.target(chat).await?;
        let branch = {
            let repo = self.git.open(&target.dir).await?;
            repo.branch(&target.dir).await
        };
        let output = self
            .call(
                chat,
                target.project,
                COMMIT_TOOL,
                serde_json::json!({
                    "chat": chat.to_string(),
                    "branch": branch,
                    "message": message,
                    "paths": paths,
                }),
                asked,
            )
            .await?;
        Ok(output.detail.unwrap_or_default())
    }

    /// Discards changes after the card is approved.
    pub async fn discard(&self, chat: ChatId, paths: Vec<String>) -> Result<(), ChatError> {
        self.discard_for(chat, paths, None).await
    }

    pub async fn discard_for(
        &self,
        chat: ChatId,
        paths: Vec<String>,
        asked: Option<String>,
    ) -> Result<(), ChatError> {
        self.agreed(chat).await?;
        let target = self.target(chat).await?;
        self.call(
            chat,
            target.project,
            DISCARD_TOOL,
            serde_json::json!({
                "chat": chat.to_string(),
                "folder": target.dir.to_string_lossy(),
                "paths": paths,
            }),
            asked,
        )
        .await?;
        Ok(())
    }

    /// Pushes after the card is approved: the chat's own branch when it
    /// has a worktree, otherwise the branch checked out.
    pub async fn push(&self, chat: ChatId) -> Result<String, ChatError> {
        self.push_for(chat, None).await
    }

    pub async fn push_for(&self, chat: ChatId, asked: Option<String>) -> Result<String, ChatError> {
        self.agreed(chat).await?;
        let target = self.target(chat).await?;
        let branch = match &target.own_branch {
            Some(own) => own.clone(),
            None => {
                let repo = self.git.open(&target.dir).await?;
                repo.branch(&target.dir).await.ok_or(GitError::Refused(
                    "No branch is checked out (detached HEAD).".into(),
                ))?
            }
        };
        let output = self
            .call(
                chat,
                target.project,
                PUSH_TOOL,
                serde_json::json!({"chat": chat.to_string(), "branch": branch}),
                asked,
            )
            .await?;
        Ok(output.detail.unwrap_or_default())
    }

    /// The preview card's starting point for a request: the chat's title
    /// (or the only commit's subject), the commits as the description,
    /// the default branch as base, as a draft.
    pub async fn pull_request_preview(&self, chat: ChatId) -> Result<PullRequest, ChatError> {
        let target = self.target(chat).await?;
        let record = self.record(chat).await?;
        let repo = self.git.open(&target.dir).await?;
        let head = repo
            .branch(&target.dir)
            .await
            .ok_or(GitError::Refused("No branch is checked out.".into()))?;
        let protected = repo.protected_branches(&target.dir).await;
        let base = target
            .base_branch
            .clone()
            .filter(|b| b != &head)
            .or_else(|| {
                ["main", "master"]
                    .into_iter()
                    .find(|b| protected.contains(*b))
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "main".into());
        let from = if repo
            .commit_of(&target.dir, &format!("refs/remotes/origin/{base}"))
            .await
            .is_some()
        {
            format!("origin/{base}")
        } else {
            base.clone()
        };
        let subjects = repo
            .subjects_since(&target.dir, &from, MAX_SUBJECTS)
            .await
            .unwrap_or_default();
        let title = match subjects.as_slice() {
            [only] => only.clone(),
            _ => record.title.clone(),
        };
        let description = subjects
            .iter()
            .map(|s| format!("- {s}"))
            .collect::<Vec<_>>()
            .join("\n");
        Ok(PullRequest {
            title: clean(&title, 200),
            description,
            base,
            head,
            draft: true,
        })
    }

    /// Opens the request as the user edited the preview, after its card.
    /// Returns its URL.
    pub async fn open_pull_request(
        &self,
        chat: ChatId,
        request: PullRequest,
    ) -> Result<String, ChatError> {
        self.open_pull_request_for(chat, request, None).await
    }

    pub async fn open_pull_request_for(
        &self,
        chat: ChatId,
        request: PullRequest,
        asked: Option<String>,
    ) -> Result<String, ChatError> {
        self.agreed(chat).await?;
        let target = self.target(chat).await?;
        if let Some(own) = &target.own_branch
            && own != &request.head
        {
            return Err(ChatError::Invalid(format!(
                "This chat's requests come from its own branch {own}."
            )));
        }
        let kind = {
            let repo = self.git.open(&target.dir).await?;
            self.forge().kind(&repo, &target.dir).await
        }
        .ok_or_else(|| {
            ChatError::Invalid(
                "origin isn't on GitHub or GitLab, so gh or glab can't open a request.".into(),
            )
        })?;
        let output = self
            .call(
                chat,
                target.project,
                PULL_REQUEST_TOOL,
                serde_json::json!({
                    "chat": chat.to_string(),
                    "forge": match kind { ForgeKind::GitHub => "github", ForgeKind::GitLab => "gitlab" },
                    "title": request.title,
                    "description": request.description,
                    "base": request.base,
                    "head": request.head,
                    "draft": request.draft,
                }),
                asked,
            )
            .await?;
        Ok(output.detail.unwrap_or_default())
    }
}

/// Files in a stable order for the view: conflicts first, then by path.
pub fn ordered(files: &[ChangedFile]) -> Vec<ChangedFile> {
    let mut files = files.to_vec();
    files.sort_by(|a, b| {
        let conflict = |f: &ChangedFile| f.change != crate::git::FileChange::Conflicted;
        (conflict(a), &a.path).cmp(&(conflict(b), &b.path))
    });
    files
}

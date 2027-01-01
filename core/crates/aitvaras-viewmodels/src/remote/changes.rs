//! The Changes view of a chat that runs on another device
//! (design/components/changes-and-worktrees.md): git runs there, and every
//! action passes the policy there (D14).
//!
//! Push, Discard and a pull request wait for the user's answer on a card,
//! and a commit for its hooks, which can take minutes. So an action is
//! started once under an ID, and the app asks for its result until there is
//! one. A connection that breaks meanwhile neither ends nor repeats it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_contain::lock;
use aitvaras_mesh::DeviceId;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::time::Instant;
use uuid::Uuid;

use super::commands::needs_screen;
use super::devices::DeviceLink;
use super::wire::{Action, Reply};
use crate::changes::{ChangesView, PullRequestDraft};
use crate::core::{Core, RemoteDevice, unexpected};
use crate::error::CoreError;

/// What the list of files and a diff may take as JSON, of the 1 MiB that a
/// message has.
const FILES_ROOM: usize = 512 * 1024;
const DIFF_ROOM: usize = 768 * 1024;
/// How long the device waits with "not yet"; less than the app's deadline.
const ANSWER_WITHIN: Duration = Duration::from_secs(5);
/// How long reading waits there while git is at work, such as for a hook.
pub(super) const READ_WITHIN: Duration = Duration::from_secs(60);
/// The app's deadline for that; longer, or a busy repository would count as an
/// offline device.
pub(super) const READ_DEADLINE: Duration = Duration::from_secs(70);
/// How long the app goes on asking a device that doesn't answer.
const AWAY_WITHIN: Duration = Duration::from_secs(60);
const ASK_AGAIN: Duration = Duration::from_secs(1);
/// Actions of one device that may wait at once.
const MAX_WAITING: usize = 8;
/// How long a result waits to be fetched.
const KEPT: Duration = Duration::from_secs(60 * 60);

/// What the user does in the Changes view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum GitAct {
    /// All changes, when `paths` is empty.
    Commit {
        message: String,
        paths: Vec<String>,
    },
    Discard {
        paths: Vec<String>,
    },
    Push,
    OpenPullRequest {
        request: PullRequestDraft,
    },
    AcceptGitState,
    RecreateWorktree,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChangesAction {
    Show {
        chat: String,
    },
    Diff {
        chat: String,
        path: String,
    },
    PullRequest {
        chat: String,
    },
    /// The same `id` again starts nothing new.
    Start {
        id: Uuid,
        chat: String,
        act: GitAct,
    },
    Result {
        id: Uuid,
    },
}

/// The answer to a [`ChangesAction`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChangesReply {
    Changes {
        view: ChangesView,
    },
    Diff {
        text: String,
    },
    PullRequest {
        draft: PullRequestDraft,
    },
    /// What the action said; `None` while it runs or waits for its card.
    Done {
        said: Option<String>,
    },
}

type Outcome = Option<Result<String, CoreError>>;

struct Job {
    outcome: watch::Receiver<Outcome>,
    started: Instant,
}

/// The actions other devices started here.
#[derive(Default)]
pub(super) struct GitJobs(Mutex<HashMap<(DeviceId, Uuid), Job>>);

impl GitJobs {
    fn start(
        &self,
        core: &Arc<Core>,
        from: DeviceId,
        id: Uuid,
        chat: String,
        act: GitAct,
    ) -> Result<(), CoreError> {
        let mut jobs = lock(&self.0);
        jobs.retain(|_, job| job.outcome.borrow().is_none() || job.started.elapsed() < KEPT);
        if jobs.contains_key(&(from, id)) {
            return Ok(());
        }
        let waits = |((of, _), job): (&(DeviceId, Uuid), &Job)| {
            *of == from && job.outcome.borrow().is_none()
        };
        if jobs.iter().filter(|job| waits(*job)).count() >= MAX_WAITING {
            return Err(CoreError::Invalid {
                message: "Answer the cards that wait first.".into(),
            });
        }
        let (done, outcome) = watch::channel(None);
        let core = core.clone();
        tokio::spawn(async move {
            let result = core.git_act_for(&chat, act, &from).await;
            done.send_replace(Some(result));
        });
        let started = Instant::now();
        jobs.insert((from, id), Job { outcome, started });
        Ok(())
    }

    /// What it came to, or `None` while there is nothing yet.
    async fn result(&self, from: DeviceId, id: Uuid) -> Result<Option<String>, CoreError> {
        let stopped = || CoreError::Invalid {
            message: "Aitvaras restarted there before this was done. Look at the changes again."
                .into(),
        };
        let mut outcome = {
            let jobs = lock(&self.0);
            jobs.get(&(from, id)).ok_or_else(stopped)?.outcome.clone()
        };
        match tokio::time::timeout(ANSWER_WITHIN, outcome.wait_for(Option::is_some)).await {
            Err(_) => Ok(None),
            Ok(Err(_)) => Err(stopped()),
            Ok(Ok(result)) => result.clone().transpose(),
        }
    }
}

/// For another device: only one with a screen, where a user looks and clicks.
pub(super) async fn act(
    jobs: &GitJobs,
    core: &Arc<Core>,
    from: DeviceId,
    action: ChangesAction,
) -> Result<ChangesReply, CoreError> {
    needs_screen(core, from).await?;
    Ok(match action {
        ChangesAction::Show { chat } => ChangesReply::Changes {
            view: fitting(unless_busy(core.chat_changes(&chat)).await?),
        },
        ChangesAction::Diff { chat, path } => ChangesReply::Diff {
            text: cut(unless_busy(core.chat_diff(&chat, &path)).await?),
        },
        ChangesAction::PullRequest { chat } => ChangesReply::PullRequest {
            draft: unless_busy(core.pull_request_preview(&chat)).await?,
        },
        ChangesAction::Start { id, chat, act } => {
            jobs.start(core, from, id, chat, act)?;
            ChangesReply::Done {
                said: jobs.result(from, id).await?,
            }
        }
        ChangesAction::Result { id } => ChangesReply::Done {
            said: jobs.result(from, id).await?,
        },
    })
}

async fn unless_busy<T>(
    reading: impl Future<Output = Result<T, CoreError>>,
) -> Result<T, CoreError> {
    let busy = |_| CoreError::Invalid {
        message: "Git is still at work in this folder. Try again in a moment.".into(),
    };
    tokio::time::timeout(READ_WITHIN, reading)
        .await
        .map_err(busy)?
}

fn weight(value: &impl Serialize) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |json| json.len())
}

/// As many files as one message takes; the view counts the rest.
fn fitting(mut view: ChangesView) -> ChangesView {
    let mut room = FILES_ROOM;
    let mut shown = 0;
    for file in &view.files {
        let Some(left) = room.checked_sub(weight(file) + 1) else {
            break;
        };
        room = left;
        shown += 1;
    }
    view.more_files = u32::try_from(view.files.len() - shown).unwrap_or(u32::MAX);
    view.files.truncate(shown);
    view
}

/// As many lines as one message takes. Control characters take six times
/// their length there.
fn cut(text: String) -> String {
    if weight(&text) <= DIFF_ROOM {
        return text;
    }
    let mut room = DIFF_ROOM;
    let mut end = 0;
    for line in text.split_inclusive('\n') {
        let Some(left) = room.checked_sub(weight(&line)) else {
            break;
        };
        room = left;
        end += line.len();
    }
    format!("{}… (the rest is too long to show here)\n", &text[..end])
}

impl RemoteDevice {
    async fn changes(&self, action: ChangesAction) -> Result<ChangesReply, CoreError> {
        match self.act(Action::Changes { action }).await? {
            Reply::Changes { reply } => Ok(reply),
            _ => Err(unexpected()),
        }
    }

    /// [`Core::chat_changes`] of a chat there.
    pub async fn chat_changes(&self, chat: &str) -> Result<ChangesView, CoreError> {
        let chat = chat.to_owned();
        match self.changes(ChangesAction::Show { chat }).await? {
            ChangesReply::Changes { view } => Ok(view),
            _ => Err(unexpected()),
        }
    }

    /// [`Core::chat_diff`] of a chat there.
    pub async fn chat_diff(&self, chat: &str, path: &str) -> Result<String, CoreError> {
        let (chat, path) = (chat.to_owned(), path.to_owned());
        match self.changes(ChangesAction::Diff { chat, path }).await? {
            ChangesReply::Diff { text } => Ok(text),
            _ => Err(unexpected()),
        }
    }

    /// [`Core::pull_request_preview`] of a chat there.
    pub async fn pull_request_preview(&self, chat: &str) -> Result<PullRequestDraft, CoreError> {
        let chat = chat.to_owned();
        match self.changes(ChangesAction::PullRequest { chat }).await? {
            ChangesReply::PullRequest { draft } => Ok(draft),
            _ => Err(unexpected()),
        }
    }

    /// [`Core::commit_changes`] of a chat there.
    pub async fn commit_changes(
        &self,
        chat: &str,
        message: &str,
        paths: Vec<String>,
    ) -> Result<String, CoreError> {
        let message = message.to_owned();
        self.git_act(chat, GitAct::Commit { message, paths }).await
    }

    /// [`Core::discard_changes`] of a chat there.
    pub async fn discard_changes(&self, chat: &str, paths: Vec<String>) -> Result<(), CoreError> {
        self.git_act(chat, GitAct::Discard { paths })
            .await
            .map(drop)
    }

    /// [`Core::push_chat_branch`] of a chat there.
    pub async fn push_chat_branch(&self, chat: &str) -> Result<String, CoreError> {
        self.git_act(chat, GitAct::Push).await
    }

    /// [`Core::open_pull_request`] for a chat there.
    pub async fn open_pull_request(
        &self,
        chat: &str,
        request: PullRequestDraft,
    ) -> Result<String, CoreError> {
        self.git_act(chat, GitAct::OpenPullRequest { request })
            .await
    }

    /// [`Core::accept_git_state`] for a chat there.
    pub async fn accept_git_state(&self, chat: &str) -> Result<(), CoreError> {
        self.git_act(chat, GitAct::AcceptGitState).await.map(drop)
    }

    /// [`Core::recreate_worktree`] for a chat there.
    pub async fn recreate_worktree(&self, chat: &str) -> Result<(), CoreError> {
        self.git_act(chat, GitAct::RecreateWorktree).await.map(drop)
    }

    /// Does `act` there and returns what it said, once its card is answered
    /// and it ran.
    async fn git_act(&self, chat: &str, act: GitAct) -> Result<String, CoreError> {
        let id = Uuid::new_v4();
        let start = ChangesAction::Start {
            id,
            chat: chat.to_owned(),
            act,
        };
        let online = || self.client.link(&self.device()) == Some(DeviceLink::Online);
        let was_online = online();
        let mut reply = self.changes(start.clone()).await;
        // A device that went away just now may have got it, and only its
        // answer is lost. The same ID again starts nothing a second time.
        let maybe = was_online && !online();
        let mut started = false;
        let mut away: Option<Instant> = None;
        loop {
            match reply {
                Ok(ChangesReply::Done { said: Some(said) }) => return Ok(said),
                Ok(ChangesReply::Done { said: None }) => {
                    started = true;
                    away = None;
                }
                Ok(_) => return Err(unexpected()),
                // It goes on there, whatever the connection does.
                Err(CoreError::Unreachable { .. })
                    if (started || maybe)
                        && away.get_or_insert_with(Instant::now).elapsed() < AWAY_WITHIN =>
                {
                    tokio::time::sleep(ASK_AGAIN).await;
                }
                Err(CoreError::Unreachable { message }) if started || maybe => {
                    return Err(CoreError::Unreachable {
                        message: format!(
                            "{message} It may still be done there. Look at the changes once it's back."
                        ),
                    });
                }
                Err(error) => return Err(error),
            }
            let next = match started {
                true => ChangesAction::Result { id },
                false => start.clone(),
            };
            reply = self.changes(next).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::{ChangedFileRow, FileChangeKind};

    #[test]
    fn a_long_list_of_files_is_cut_to_one_message() {
        let file = |n: usize| ChangedFileRow {
            path: format!("{n}/{}", "\u{1}".repeat(100)),
            change: FileChangeKind::Untracked,
            from: None,
            staged: false,
        };
        let view = |count| ChangesView {
            folder: "/site".into(),
            in_worktree: false,
            branch: None,
            upstream: None,
            ahead: 0,
            behind: 0,
            files: (0..count).map(file).collect(),
            disagreement: None,
            push_refusal: None,
            forge: None,
            more_files: 0,
        };
        assert_eq!(fitting(view(3)), view(3));
        let cut = fitting(view(5_000));
        assert_eq!(cut.files.len() + cut.more_files as usize, 5_000);
        assert!(cut.more_files > 0 && cut.files.len() > 100);
        assert!(weight(&cut) < FILES_ROOM + 1_024);
    }

    #[test]
    fn a_long_diff_is_cut_after_a_line() {
        let short = "@@ -1 +1 @@\n+a\n".to_owned();
        assert_eq!(cut(short.clone()), short);
        let long = format!("@@ -1 +1 @@\n{}", "+\u{1}é\n".repeat(200_000));
        let shown = cut(long);
        assert!(weight(&shown) < DIFF_ROOM + 1_024);
        assert!(shown.ends_with("é\n… (the rest is too long to show here)\n"));
    }
}

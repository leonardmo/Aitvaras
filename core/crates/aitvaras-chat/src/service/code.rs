//! A chat starts only where its project's code is (projects.md, "The code
//! on each device"): it waits for a download, or says what is missing.

use std::path::Path;
use std::sync::Arc;

use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::{project_code, worktrees};

use super::{ChatError, ChatService, Session, lock};
use crate::git::foreign_repository;

/// Whether a project's files are on this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeHere {
    Yes,
    /// They are on their way, and why it takes: a message waits for them.
    Coming(String),
    /// Something the user has to settle first.
    Missing(String),
}

impl ChatService {
    /// Whether an agent of `project` finds its files here. Asking brings
    /// them here if they are missing: a chat is about to start.
    pub(super) async fn code_here(&self, project: ProjectId) -> CodeHere {
        if project == ProjectId::GENERAL {
            return CodeHere::Yes;
        }
        match self.context.get() {
            Some(context) => context.code(project).await,
            None => CodeHere::Yes,
        }
    }

    /// The same for a chat, whose own worktree has them.
    pub(super) async fn chat_code_here(
        &self,
        chat: ChatId,
        project: ProjectId,
    ) -> Result<CodeHere, ChatError> {
        if self.worktree(chat).await?.is_some() {
            return Ok(CodeHere::Yes);
        }
        Ok(self.code_here(project).await)
    }

    /// Says once in the chat why its message waits.
    pub(super) async fn wait_for_code(&self, chat: ChatId, why: &str) {
        let said = lock(&self.code_waits).insert(chat, why.to_owned());
        if said.as_deref() != Some(why) {
            let _ = self.notice(chat, why).await;
        }
    }

    /// Gives the chat the worktree it was started for, now that the code is
    /// here. The caller holds the chat's `sending`.
    pub(super) async fn settle_worktree(
        &self,
        chat: ChatId,
        project: ProjectId,
    ) -> Result<(), ChatError> {
        lock(&self.code_waits).remove(&chat);
        let wanted = self
            .read(move |store| store.read(|conn| project_code::wants_worktree(conn, chat)))
            .await?;
        if !wanted {
            return Ok(());
        }
        let worktree = match self.worktree(chat).await? {
            Some(_) => None,
            None => Some(self.create_worktree(chat, project).await?.0),
        };
        let registered = worktree.clone();
        let stored = self
            .store
            .write(move |ctx| {
                if let Some(worktree) = &registered {
                    worktrees::insert(ctx, worktree)?;
                }
                project_code::want_worktree(ctx, chat, false)
            })
            .await;
        if let (Err(_), Some(worktree)) = (&stored, &worktree) {
            self.drop_worktree(worktree).await;
        }
        Ok(stored?)
    }

    /// The project's folder was replaced by the one with the code: agents
    /// that idle in the old one start again where it is now.
    pub async fn folder_replaced(&self, project: ProjectId) {
        let chats: Vec<ChatId> = lock(&self.sessions)
            .values()
            .filter(|session| session.project == project)
            .map(|session| session.chat)
            .collect();
        for chat in chats {
            let idle = self
                .record(chat)
                .await
                .is_ok_and(|record| !record.status.is_active());
            if idle && matches!(self.worktree(chat).await, Ok(None)) {
                self.relaunch_in_place(chat).await;
            }
        }
    }

    /// The project's code arrived: what waited for it goes out.
    pub async fn code_arrived(self: &Arc<Self>, project: ProjectId) {
        let waiting = self
            .read(move |store| store.read(|conn| project_code::waiting_chats(conn, project)))
            .await
            .unwrap_or_default();
        for chat in waiting {
            self.kick_queue(chat);
        }
    }

    /// Tells the agent when git would show it another project's history.
    pub(super) async fn folder_note(&self, session: &Session, cwd: &Path) -> Option<String> {
        if session.project == ProjectId::GENERAL {
            return None;
        }
        let around = foreign_repository(cwd).await?;
        Some(format!(
            "This folder has no git repository of its own. It lies inside the repository `{}`, \
             which doesn't track it: that repository's history, branches and changes are not \
             this project's, so leave them alone.",
            around.display()
        ))
    }
}

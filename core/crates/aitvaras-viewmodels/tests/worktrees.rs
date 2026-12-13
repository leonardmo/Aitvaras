//! Chats in worktrees and the Changes view through the core's API (#204).
#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::process::Command;

use aitvaras_agents::TurnOutcome;
use aitvaras_viewmodels::{
    ChatAgent, ChatsListener, CoreError, FileChangeKind, ProjectStorage, WorktreeRemovalResult,
};
use common::chat::{ChatsMirror, open_chats};

fn sh(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worktree_chat_shows_its_branch_and_its_changes() {
    let c = open_chats().await;
    let core = &c.h.core;
    let root = c.h.dir.path().canonicalize().unwrap();
    let repo = root.join("repo");
    std::fs::create_dir(&repo).unwrap();
    sh(&repo, &["init", "-q", "-b", "main"]);
    sh(&repo, &["config", "user.name", "Alex"]);
    sh(&repo, &["config", "user.email", "alex@example.org"]);
    sh(&repo, &["config", "commit.gpgSign", "false"]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    sh(&repo, &["add", "."]);
    sh(&repo, &["commit", "-q", "-m", "First"]);

    let project = core.create_project("Site").await.unwrap().id;
    core.set_project_storage(&project, ProjectStorage::Git)
        .await
        .unwrap();
    core.set_project_folder(&project, Some(repo.to_string_lossy().into()))
        .await
        .unwrap();
    core.set_project_worktree_root(&project, Some(root.join("wt").to_string_lossy().into()))
        .await
        .unwrap();
    assert!(!core.suggests_worktree(&project).await.unwrap());

    let mirror = ChatsMirror::new();
    let _sub = core.subscribe_chats(mirror.clone() as std::sync::Arc<dyn ChatsListener>);
    let chat = core
        .start_chat_with(
            &project,
            ChatAgent::ClaudeCode,
            "Fix it",
            None,
            true,
            &[],
            None,
            None,
        )
        .await
        .unwrap();
    mirror
        .deliveries
        .until(|| mirror.get(&chat).is_some_and(|c| c.worktree.is_some()))
        .await;
    let worktree = mirror.get(&chat).unwrap().worktree.unwrap();
    assert!(worktree.branch.starts_with("aitvaras/chat-"));
    assert!(!worktree.gone);
    assert!(Path::new(&worktree.path).starts_with(root.join("wt")));

    let agent = c.launcher.latest().await;
    agent.emit(aitvaras_testkit::agent::turn_ended(TurnOutcome::Completed));
    mirror
        .deliveries
        .until(|| {
            mirror
                .get(&chat)
                .is_some_and(|c| c.state != aitvaras_viewmodels::ChatState::Running)
        })
        .await;

    std::fs::write(Path::new(&worktree.path).join("new.txt"), "new\n").unwrap();
    let changes = core.chat_changes(&chat).await.unwrap();
    assert!(changes.in_worktree);
    assert_eq!(changes.branch.as_deref(), Some(worktree.branch.as_str()));
    assert_eq!(changes.files.len(), 1);
    assert_eq!(changes.files[0].change, FileChangeKind::Untracked);
    assert!(
        core.chat_diff(&chat, "new.txt")
            .await
            .unwrap()
            .contains("+new")
    );
    let commit = core
        .commit_changes(&chat, "Add new.txt", vec![])
        .await
        .unwrap();
    assert_eq!(
        commit,
        sh(Path::new(&worktree.path), &["rev-parse", "HEAD"])
    );

    // Switched by hand: the core says so in its own error kind.
    sh(
        Path::new(&worktree.path),
        &["switch", "-q", "-c", "elsewhere"],
    );
    std::fs::write(Path::new(&worktree.path).join("more.txt"), "more\n").unwrap();
    assert!(matches!(
        core.commit_changes(&chat, "More", vec![]).await,
        Err(CoreError::GitStateChanged { .. })
    ));
    core.accept_git_state(&chat).await.unwrap();
    core.commit_changes(&chat, "More", vec![]).await.unwrap();

    // Not merged or pushed: removal asks first.
    let WorktreeRemovalResult::NeedsConfirmation { reason } =
        core.remove_chat_worktree(&chat, false).await.unwrap()
    else {
        panic!("removed an unpushed worktree without asking");
    };
    assert!(reason.contains("isn't merged or pushed"), "{reason}");
    assert_eq!(
        core.remove_chat_worktree(&chat, true).await.unwrap(),
        WorktreeRemovalResult::Removed
    );
    mirror
        .deliveries
        .until(|| mirror.get(&chat).is_some_and(|c| c.worktree.is_none()))
        .await;
    assert!(core.unowned_worktrees(&project).await.unwrap().is_empty());
}

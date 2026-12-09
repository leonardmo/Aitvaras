//! The chat worktree registry (#204).

#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::worktrees::{self, WorktreeRecord};
use common::open;

fn worktree(chat: ChatId, path: &str) -> WorktreeRecord {
    WorktreeRecord {
        chat,
        repo: "/home/user/repo".into(),
        path: path.into(),
        branch: format!("aitvaras/chat-{}", &chat.to_string()[..8]),
        base: "1".repeat(40),
        base_branch: Some("main".into()),
        gone: false,
        created_ms: 0,
    }
}

#[test]
fn one_worktree_per_chat_and_one_chat_per_path() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let (a, b) = (
        ChatId::new(peer.ids.as_ref()),
        ChatId::new(peer.ids.as_ref()),
    );
    let first = worktree(a, "/w/a");
    let stored = first.clone();
    peer.store
        .write_blocking(move |ctx| worktrees::insert(ctx, &stored))
        .unwrap();
    let again = worktree(a, "/w/a2");
    assert!(
        peer.store
            .write_blocking(move |ctx| worktrees::insert(ctx, &again))
            .is_err()
    );
    let same_path = worktree(b, "/w/a");
    assert!(
        peer.store
            .write_blocking(move |ctx| worktrees::insert(ctx, &same_path))
            .is_err()
    );
    let got = peer.store.read(|c| worktrees::get(c, a)).unwrap().unwrap();
    assert_eq!((got.path.as_str(), got.gone), ("/w/a", false));
    assert_eq!(
        peer.store
            .read(|c| worktrees::for_repo(c, "/home/user/repo"))
            .unwrap()
            .len(),
        1
    );

    assert!(
        peer.store
            .write_blocking(move |ctx| worktrees::set_gone(ctx, a, true))
            .unwrap()
    );
    assert!(
        !peer
            .store
            .write_blocking(move |ctx| worktrees::set_gone(ctx, a, true))
            .unwrap()
    );
    peer.store
        .write_blocking(move |ctx| worktrees::set_path(ctx, a, "/w/a-again"))
        .unwrap();
    let got = peer.store.read(|c| worktrees::get(c, a)).unwrap().unwrap();
    assert_eq!((got.path.as_str(), got.gone), ("/w/a-again", false));

    assert!(
        peer.store
            .write_blocking(move |ctx| worktrees::remove(ctx, a))
            .unwrap()
    );
    assert!(peer.store.read(|c| worktrees::get(c, a)).unwrap().is_none());
}

#[test]
fn a_project_can_choose_where_its_worktrees_go() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let project = ProjectId::GENERAL;
    assert_eq!(
        peer.store.read(|c| worktrees::root(c, project)).unwrap(),
        None
    );
    peer.store
        .write_blocking(move |ctx| worktrees::set_root(ctx, project, Some("/w/elsewhere")))
        .unwrap();
    assert_eq!(
        peer.store
            .read(|c| worktrees::root(c, project))
            .unwrap()
            .as_deref(),
        Some("/w/elsewhere")
    );
    peer.store
        .write_blocking(move |ctx| worktrees::set_root(ctx, project, None))
        .unwrap();
    assert_eq!(
        peer.store.read(|c| worktrees::root(c, project)).unwrap(),
        None
    );
}

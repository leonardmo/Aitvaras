//! Chats, transcripts, project folders and the General project.

// Helpers unwrap like the tests do (clippy.toml only covers #[test] fns).
#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::chats::{self, ChatStatus, NewChat};
use aitvaras_store::ops::{self, list_projects};
use aitvaras_store::{Change, StoreError};
use common::{Peer, open};

fn new_chat(peer: &Peer) -> ChatId {
    let id = ChatId::new(peer.ids.as_ref());
    peer.store
        .write_blocking(move |ctx| {
            chats::create(
                ctx,
                &NewChat {
                    id,
                    project: ProjectId::GENERAL,
                    agent: "claude".into(),
                    title: "Hello".into(),
                },
            )
        })
        .unwrap();
    id
}

fn write(peer: &Peer, chat: ChatId, rows: &[(u64, &str)]) -> Result<u64, StoreError> {
    let rows: Vec<(u64, String)> = rows.iter().map(|(s, j)| (*s, (*j).to_owned())).collect();
    peer.store
        .write_blocking(move |ctx| chats::write_rows(ctx, chat, &rows))
}

#[test]
fn rows_append_and_change_in_place_with_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);

    assert_eq!(write(&peer, chat, &[(1, "a"), (2, "b")]).unwrap(), 1);
    assert_eq!(write(&peer, chat, &[(2, "b2"), (3, "c")]).unwrap(), 2);

    let all = peer.store.read(|c| chats::range(c, chat, 1, 10)).unwrap();
    let texts: Vec<(u64, u64, &str)> = all
        .iter()
        .map(|r| (r.seq, r.rev, r.json.as_str()))
        .collect();
    assert_eq!(texts, [(1, 1, "a"), (2, 2, "b2"), (3, 2, "c")]);

    let changed = peer
        .store
        .read(|c| chats::changed_since(c, chat, 1, 1, 10))
        .unwrap();
    assert_eq!(changed.iter().map(|r| r.seq).collect::<Vec<_>>(), [2, 3]);
    let record = peer.store.read(|c| chats::get(c, chat)).unwrap().unwrap();
    assert_eq!((record.rows, record.rev), (3, 2));
}

#[test]
fn gaps_and_unknown_chats_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    assert!(write(&peer, chat, &[(2, "gap")]).is_err());
    assert!(write(&peer, chat, &[(0, "zero")]).is_err());
    // Nothing of a refused write is kept.
    assert_eq!(
        peer.store
            .read(|c| chats::get(c, chat))
            .unwrap()
            .unwrap()
            .rows,
        0
    );

    let bogus = ChatId::new(peer.ids.as_ref());
    assert!(matches!(
        write(&peer, bogus, &[(1, "x")]),
        Err(StoreError::NotFound("chat"))
    ));
    assert!(
        peer.store
            .write_blocking(move |ctx| chats::set_status(ctx, bogus, ChatStatus::Running, None))
            .is_err()
    );
}

#[test]
fn writes_announce_the_chat_and_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    let mut changes = peer.store.subscribe();
    write(&peer, chat, &[(1, "a")]).unwrap();
    let mut seen = vec![changes.try_recv().unwrap(), changes.try_recv().unwrap()];
    seen.sort_by_key(|c| format!("{c:?}"));
    assert_eq!(seen, [Change::Chat(chat), Change::Chats]);

    peer.store.announce(Change::Chat(chat));
    assert_eq!(changes.try_recv().unwrap(), Change::Chat(chat));
}

#[test]
fn active_chats_are_stopped_at_startup() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let running = new_chat(&peer);
    let waiting = new_chat(&peer);
    let idle = new_chat(&peer);
    for (chat, status) in [
        (running, ChatStatus::Running),
        (waiting, ChatStatus::NeedsYou),
    ] {
        peer.store
            .write_blocking(move |ctx| chats::set_status(ctx, chat, status, None))
            .unwrap();
    }
    let mut stopped = peer.store.write_blocking(chats::stop_all_active).unwrap();
    stopped.sort();
    let mut expected = vec![running, waiting];
    expected.sort();
    assert_eq!(stopped, expected);
    let status = |id| {
        peer.store
            .read(|c| chats::get(c, id))
            .unwrap()
            .unwrap()
            .status
    };
    assert_eq!(status(running), ChatStatus::Stopped);
    assert_eq!(status(waiting), ChatStatus::Stopped);
    assert_eq!(status(idle), ChatStatus::Idle);
}

#[test]
fn unseen_is_set_by_status_and_cleared_by_seen() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    peer.store
        .write_blocking(move |ctx| chats::set_status(ctx, chat, ChatStatus::Idle, Some(true)))
        .unwrap();
    let get = || peer.store.read(|c| chats::get(c, chat)).unwrap().unwrap();
    assert!(get().unseen);
    peer.store
        .write_blocking(move |ctx| chats::mark_seen(ctx, chat))
        .unwrap();
    assert!(!get().unseen);
}

#[test]
fn folders_are_per_device_settings() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let project = peer
        .store
        .write_blocking(|ctx| ctx.create_project("Site"))
        .unwrap()
        .id;
    let folder = || peer.store.read(|c| chats::folder(c, project)).unwrap();
    assert_eq!(folder(), None);
    peer.store
        .write_blocking(move |ctx| chats::set_folder(ctx, project, Some("/home/user/site")))
        .unwrap();
    assert_eq!(folder().as_deref(), Some("/home/user/site"));
    peer.store
        .write_blocking(move |ctx| chats::set_folder(ctx, project, None))
        .unwrap();
    assert_eq!(folder(), None);
    // Not part of the replicated log.
    assert!(
        peer.store
            .read(ops::all_ops)
            .unwrap()
            .iter()
            .all(|op| op.field != "folder")
    );
}

#[test]
fn general_exists_once_and_cant_be_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    assert!(
        peer.store
            .write_blocking(|ctx| ctx.ensure_general())
            .unwrap()
    );
    assert!(
        !peer
            .store
            .write_blocking(|ctx| ctx.ensure_general())
            .unwrap()
    );
    let projects = peer.store.read(list_projects).unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].id, ProjectId::GENERAL);
    assert_eq!(projects[0].name, "General");
    assert!(
        peer.store
            .write_blocking(|ctx| ctx.delete_project(ProjectId::GENERAL))
            .is_err()
    );
    assert_eq!(peer.store.read(list_projects).unwrap().len(), 1);
}

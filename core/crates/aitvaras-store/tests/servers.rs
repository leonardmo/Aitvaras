//! The servers a chat may work on (D42): whose yes counts, and when it ends.
#![allow(clippy::unwrap_used)]
mod common;

use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::chats::{self, NewChat};
use aitvaras_store::servers::{self, Area};
use aitvaras_store::{Store, StoreError};

fn new_chat(store: &Store) -> ChatId {
    let chat = ChatId::new(store.ids().as_ref());
    store
        .write_blocking(move |ctx| {
            chats::create(
                ctx,
                &NewChat::by_user(chat, ProjectId::GENERAL, "claude", "Chat"),
            )
        })
        .unwrap();
    chat
}

fn allow(store: &Store, chat: ChatId, place: &str, changes: bool) -> Result<(), StoreError> {
    let area = Area {
        server: "home".into(),
        place: place.into(),
        changes,
    };
    store.write_blocking(move |ctx| servers::allow(ctx, chat, &area))
}

fn now(store: &Store, chat: ChatId) -> Option<(String, bool)> {
    let area = store
        .read(|conn| servers::get(conn, &store.device_hex(), chat, "home"))
        .unwrap();
    area.map(|area| (area.place, area.changes))
}

#[test]
fn a_smaller_yes_never_narrows_and_another_place_starts_anew() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let (chat, other) = (new_chat(&store), new_chat(&store));
    allow(&store, chat, "one", false).unwrap();
    assert_eq!(now(&store, chat), Some(("one".into(), false)));
    allow(&store, chat, "one", true).unwrap();
    allow(&store, chat, "one", false).unwrap();
    assert_eq!(now(&store, chat), Some(("one".into(), true)));
    allow(&store, chat, "two", false).unwrap();
    assert_eq!(now(&store, chat), Some(("two".into(), false)));
    assert_eq!(now(&store, other), None);
}

#[test]
fn it_ends_with_the_chat_and_an_archived_chat_gets_none() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let chat = new_chat(&store);
    allow(&store, chat, "one", true).unwrap();
    let archive = |archived| {
        store
            .write_blocking(move |ctx| chats::set_archived(ctx, chat, archived))
            .unwrap();
    };
    archive(true);
    assert_eq!(now(&store, chat), None);
    assert!(allow(&store, chat, "one", true).is_err());
    archive(false);
    assert_eq!(now(&store, chat), None);
    allow(&store, chat, "one", true).unwrap();
    store
        .write_blocking(move |ctx| {
            let id = chat.as_bytes().as_slice().to_vec();
            ctx.conn()
                .execute("DELETE FROM chats WHERE id = ?1", [id])?;
            Ok(())
        })
        .unwrap();
    assert_eq!(now(&store, chat), None);
    assert!(allow(&store, chat, "one", true).is_err());
}

/// Deleting the project it was confirmed in doesn't make a server a stranger,
/// or a changed one, in the others.
#[test]
fn a_confirmed_server_outlives_the_project() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let me = store.device_hex();
    let keys = std::collections::BTreeSet::from(["ssh-ed25519 AAAA".to_owned()]);
    let (device, shown) = (me.clone(), keys.clone());
    store
        .write_blocking(move |ctx| {
            let project = ctx.create_project("Site")?.id;
            servers::know(
                ctx,
                &device,
                "home",
                "alex@home",
                "home.example.net",
                &shown,
            )?;
            ctx.delete_project(project)
        })
        .unwrap();
    let known = store.read(|conn| servers::known(conn, &me, "home.example.net"));
    assert_eq!(known.unwrap(), Some(keys));
}

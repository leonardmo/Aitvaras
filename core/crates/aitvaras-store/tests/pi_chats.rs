//! Chats on Pi: their default mode, and a Full access that keeps the
//! sandbox and never passes between Pi and another agent
//! (local-models.md, "Full access").

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use aitvaras_model::settings::id;
use aitvaras_model::{ChatId, Mode, ProjectId};
use aitvaras_store::chats::{self, ChatRecord, ChatStatus, NewChat};
use aitvaras_store::{StoreError, backends};
use common::{Peer, open_migrated};
use serde_json::json;

type World = (Peer, ProjectId);

/// A store with one project.
fn world(dir: &Path) -> World {
    let peer = open_migrated(dir, 1);
    let project = peer.store.write_blocking(|ctx| ctx.create_project("P"));
    let project = project.unwrap().id;
    (peer, project)
}

fn chat_by((peer, project): &World, agent: &str, mode: Option<Mode>, user_started: bool) -> ChatId {
    let (id, project) = (ChatId::new(peer.ids.as_ref()), *project);
    let agent = agent.to_owned();
    peer.store
        .write_blocking(move |ctx| {
            let chat = NewChat {
                id,
                project,
                agent,
                title: "Hello".into(),
                mode,
                user_started,
                model: "m".into(),
                effort: String::new(),
            };
            chats::create(ctx, &chat).map(|_| ())
        })
        .unwrap();
    id
}

fn new_chat(world: &World, agent: &str, mode: Option<Mode>) -> ChatId {
    chat_by(world, agent, mode, true)
}

fn get(world: &World, chat: ChatId) -> ChatRecord {
    world
        .0
        .store
        .read(|c| chats::get(c, chat))
        .unwrap()
        .unwrap()
}

fn set_mode(world: &World, chat: ChatId, mode: Mode) {
    world
        .0
        .store
        .write_blocking(move |ctx| chats::set_mode(ctx, chat, mode))
        .unwrap();
}

fn leave(world: &World, chat: ChatId, leaves: bool) -> Result<(), StoreError> {
    let record = get(world, chat);
    // Between the end of its time and the sweep the core refuses.
    let ended = record.full_access_ended(world.0.store.now_ms());
    let done = world
        .0
        .store
        .write_blocking(move |ctx| chats::set_leaves_sandbox(ctx, chat, leaves));
    if leaves {
        let offered = record.may_leave_sandbox() && !ended;
        assert_eq!(offered, done.is_ok(), "the apps offer what is possible");
    }
    done
}

fn pick(world: &World, chat: ChatId, agent: &'static str) {
    world
        .0
        .store
        .write_blocking(move |ctx| backends::pick(ctx, chat, agent, "m", ""))
        .unwrap();
}

fn status(world: &World, chat: ChatId, status: ChatStatus) {
    world
        .0
        .store
        .write_blocking(move |ctx| chats::set_status(ctx, chat, status, None))
        .unwrap();
}

#[test]
fn ask_is_the_default_on_pi_whatever_other_agents_use() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    assert_eq!(get(&w, new_chat(&w, "claude", None)).mode, Mode::Auto);
    assert_eq!(get(&w, new_chat(&w, "pi", None)).mode, Mode::Ask);

    // A mode chosen with another agent doesn't count for Pi, nor back.
    let claude = new_chat(&w, "claude", None);
    set_mode(&w, claude, Mode::FullAccess);
    set_mode(&w, claude, Mode::Auto);
    assert_eq!(get(&w, new_chat(&w, "pi", None)).mode, Mode::Ask);
    let pi = new_chat(&w, "pi", None);
    set_mode(&w, claude, Mode::Ask);
    set_mode(&w, pi, Mode::Auto);
    assert_eq!(get(&w, new_chat(&w, "pi", None)).mode, Mode::Auto);
    assert_eq!(get(&w, new_chat(&w, "claude", None)).mode, Mode::Ask);

    // The project's own mode comes first.
    let project = w.1;
    w.0.store
        .write_blocking(move |ctx| ctx.set_setting(id::PROJECT_MODE, Some(project), json!("ask")))
        .unwrap();
    assert_eq!(get(&w, new_chat(&w, "pi", None)).mode, Mode::Ask);
}

#[test]
fn full_access_on_pi_keeps_the_sandbox_until_the_user_leaves_it() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    let chat = new_chat(&w, "pi", Some(Mode::Auto));
    assert!(leave(&w, chat, true).is_err(), "not in Full access");
    set_mode(&w, chat, Mode::FullAccess);
    assert!(get(&w, chat).sandboxed());
    leave(&w, chat, true).unwrap();
    let record = get(&w, chat);
    assert!(!record.sandboxed() && record.leaves_sandbox());
    leave(&w, chat, false).unwrap();
    assert!(get(&w, chat).sandboxed());

    // The choice ends with Full access and doesn't come back with it.
    leave(&w, chat, true).unwrap();
    set_mode(&w, chat, Mode::Ask);
    assert!(get(&w, chat).sandboxed());
    set_mode(&w, chat, Mode::FullAccess);
    assert!(get(&w, chat).sandboxed());

    // Also when its time is up.
    leave(&w, chat, true).unwrap();
    w.0.clock
        .advance_ms(get(&w, chat).full_access_until_ms.unwrap());
    w.0.store
        .write_blocking(move |ctx| chats::end_full_access(ctx, chat).map(|_| ()))
        .unwrap();
    assert!(get(&w, chat).sandboxed());
    assert!(!get(&w, chat).leaves_sandbox());
}

#[test]
fn only_the_users_own_chat_on_pi_can_leave_the_sandbox() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    let claude = new_chat(&w, "claude", None);
    set_mode(&w, claude, Mode::FullAccess);
    assert!(leave(&w, claude, true).is_err());
    assert!(!get(&w, claude).sandboxed(), "as before");

    let triggered = chat_by(&w, "pi", Some(Mode::Ask), false);
    set_mode(&w, triggered, Mode::FullAccess);
    assert!(leave(&w, triggered, true).is_err());
    assert!(get(&w, triggered).sandboxed());

    // A switch to Pi that hasn't happened yet isn't a chat on Pi.
    let switching = new_chat(&w, "claude", Some(Mode::Ask));
    pick(&w, switching, "pi");
    set_mode(&w, switching, Mode::FullAccess);
    assert!(leave(&w, switching, true).is_err());
    assert!(get(&w, switching).sandboxed());

    // Time's up, before the sweep ended it.
    let late = new_chat(&w, "pi", Some(Mode::Ask));
    set_mode(&w, late, Mode::FullAccess);
    let until = get(&w, late).full_access_until_ms.unwrap();
    w.0.clock.advance_ms(until);
    assert!(leave(&w, late, true).is_err());
}

#[test]
fn a_switch_between_pi_and_another_agent_ends_full_access() {
    for (from, to) in [("claude", "pi"), ("pi", "claude"), ("codex", "pi")] {
        for outside in [false, true] {
            if outside && from != "pi" {
                continue;
            }
            let dir = tempfile::tempdir().unwrap();
            let w = world(dir.path());
            let chat = new_chat(&w, from, Some(Mode::Ask));
            set_mode(&w, chat, Mode::FullAccess);
            if outside {
                leave(&w, chat, true).unwrap();
            }
            pick(&w, chat, to);
            let record = get(&w, chat);
            assert_eq!(record.mode, Mode::Ask, "{from} to {to}");
            assert!(record.sandboxed(), "{from} to {to}");
            // Picking the first agent again doesn't bring it back.
            pick(&w, chat, from);
            assert_eq!(get(&w, chat).mode, Mode::Ask);
        }
    }
    // Between the other agents it stays.
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    let chat = new_chat(&w, "claude", Some(Mode::Ask));
    set_mode(&w, chat, Mode::FullAccess);
    pick(&w, chat, "codex");
    assert_eq!(get(&w, chat).mode, Mode::FullAccess);
}

#[test]
fn a_switch_during_a_turn_ends_full_access_when_it_happens() {
    for (from, to) in [("claude", "pi"), ("pi", "claude")] {
        let dir = tempfile::tempdir().unwrap();
        let w = world(dir.path());
        let chat = new_chat(&w, from, Some(Mode::Ask));
        set_mode(&w, chat, Mode::FullAccess);
        status(&w, chat, ChatStatus::Running);
        pick(&w, chat, to);
        assert_eq!(get(&w, chat).mode, Mode::FullAccess, "the turn keeps it");
        status(&w, chat, ChatStatus::Idle);
        w.0.store
            .write_blocking(move |ctx| backends::apply(ctx, chat, 0, None).map(|_| ()))
            .unwrap();
        let record = get(&w, chat);
        assert_eq!((record.agent.as_str(), record.mode), (to, Mode::Ask));
        assert!(record.sandboxed());
    }
}

/// No subchat may leave the sandbox. Once its parent is deleted, one the user
/// started is a chat like any other; one an agent proposed still stays.
#[test]
fn a_subchat_never_leaves_the_sandbox() {
    for by_user in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let world = world(dir.path());
        let parent = new_chat(&world, "pi", None);
        let child = chat_by(&world, "pi", None, by_user);
        let store = &world.0.store;
        store
            .write_blocking(move |ctx| {
                aitvaras_store::subchats::attach(ctx, child, parent, None, None)?;
                chats::set_full_access(ctx, parent, true)?;
                chats::set_full_access(ctx, child, true)
            })
            .unwrap();
        leave(&world, parent, true).unwrap();
        assert_eq!(get(&world, child).mode, Mode::FullAccess);
        leave(&world, child, true).unwrap_err();
        store
            .write_blocking(move |ctx| {
                aitvaras_store::mirrors::delete_own(ctx, parent)?;
                chats::set_full_access(ctx, child, true)
            })
            .unwrap();
        // The parent's choice didn't pass to it.
        assert!(get(&world, child).sandboxed());
        assert_eq!(leave(&world, child, true).is_ok(), by_user);
        assert_eq!(get(&world, child).sandboxed(), !by_user);
    }
}

//! A chat's backends for switching the agent (#282): the pending switch,
//! parked sessions with their watermarks, held messages and windows.

#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::StoreError;
use aitvaras_store::backends;
use aitvaras_store::chats::{self, ChatStatus, NewChat};
use aitvaras_store::meters;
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
                    mode: None,
                    user_started: true,
                    model: "opus-x".into(),
                    effort: "high".into(),
                },
            )
        })
        .unwrap();
    peer.store
        .write_blocking(move |ctx| {
            chats::set_session(ctx, id, "native-1")?;
            chats::write_rows(ctx, id, &[(1, "a".into()), (2, "b".into())]).map(|_| ())
        })
        .unwrap();
    id
}

#[test]
fn a_pick_waits_for_the_next_turn_and_keeps_the_running_model() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    let record = peer.store.read(|c| chats::get(c, chat)).unwrap().unwrap();
    assert_eq!(record.ran, "claude");
    assert!(!record.switch_pending());

    peer.store
        .write_blocking(move |ctx| backends::pick(ctx, chat, "codex", "gpt-x", "low"))
        .unwrap();
    let record = peer.store.read(|c| chats::get(c, chat)).unwrap().unwrap();
    assert!(record.switch_pending());
    assert_eq!(record.running_agent(), "claude");
    assert_eq!(record.running_model(), ("opus-x".into(), "high".into()));
    assert_eq!(
        (record.model.as_str(), record.effort.as_str()),
        ("gpt-x", "low")
    );
    assert_eq!(
        record.session.as_deref(),
        Some("native-1"),
        "still Claude's"
    );

    // Picking Claude again cancels the switch.
    peer.store
        .write_blocking(move |ctx| backends::pick(ctx, chat, "claude", "opus-x", "high"))
        .unwrap();
    assert!(
        !peer
            .store
            .read(|c| chats::get(c, chat))
            .unwrap()
            .unwrap()
            .switch_pending()
    );
}

#[test]
fn applying_parks_the_old_session_and_unparks_the_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    peer.store
        .write_blocking(move |ctx| backends::pick(ctx, chat, "codex", "gpt-x", ""))
        .unwrap();
    let applied = peer
        .store
        .write_blocking(move |ctx| backends::apply(ctx, chat, 0, Some("catch up")))
        .unwrap()
        .unwrap();
    assert_eq!(applied.from, "claude");
    assert_eq!(applied.session, None, "Codex never ran here");
    let record = peer.store.read(|c| chats::get(c, chat)).unwrap().unwrap();
    assert_eq!((record.ran.as_str(), record.session), ("codex", None));
    let parked = peer.store.read(|c| backends::parked(c, chat)).unwrap();
    assert_eq!(parked.len(), 1);
    assert_eq!(
        (
            parked[0].backend.as_str(),
            parked[0].session.as_deref(),
            parked[0].seen
        ),
        ("claude", Some("native-1"), 2)
    );
    // No switch pending: nothing to apply.
    assert_eq!(
        peer.store
            .write_blocking(move |ctx| backends::apply(ctx, chat, 0, None))
            .unwrap(),
        None
    );

    // Switching back before Codex's catch-up was acknowledged parks Codex
    // where it started: it never got those rows.
    peer.store
        .write_blocking(move |ctx| {
            chats::set_session(ctx, chat, "native-2")?;
            chats::write_rows(ctx, chat, &[(3, "c".into())]).map(|_| ())?;
            backends::pick(ctx, chat, "claude", "opus-x", "")
        })
        .unwrap();
    let applied = peer
        .store
        .write_blocking(move |ctx| backends::apply(ctx, chat, 2, None))
        .unwrap()
        .unwrap();
    assert_eq!(applied.session.as_deref(), Some("native-1"));
    let codex = peer
        .store
        .read(|c| backends::parked_one(c, chat, "codex"))
        .unwrap()
        .unwrap();
    assert_eq!(
        (codex.session.as_deref(), codex.seen),
        (Some("native-2"), 0)
    );
}

#[test]
fn only_the_acknowledged_catch_up_is_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    peer.store
        .write_blocking(move |ctx| {
            backends::pick(ctx, chat, "codex", "gpt-x", "")?;
            backends::apply(ctx, chat, 0, Some("first")).map(|_| ())
        })
        .unwrap();
    peer.store
        .write_blocking(move |ctx| backends::acknowledged(ctx, chat, "other"))
        .unwrap();
    let catch_up = |peer: &Peer| {
        peer.store
            .read(|c| aitvaras_store::moves::catch_up(c, chat))
            .unwrap()
    };
    assert_eq!(catch_up(&peer).as_deref(), Some("first"));
    peer.store
        .write_blocking(move |ctx| backends::acknowledged(ctx, chat, "first"))
        .unwrap();
    assert_eq!(catch_up(&peer), None);
}

#[test]
fn a_held_message_makes_the_chat_wait_even_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    peer.store
        .write_blocking(move |ctx| backends::hold(ctx, chat, "{}"))
        .unwrap();
    assert!(matches!(
        peer.store
            .write_blocking(move |ctx| backends::hold(ctx, chat, "{}")),
        Err(StoreError::Refused(_))
    ));
    let status = |peer: &Peer| {
        peer.store
            .read(|c| chats::get(c, chat))
            .unwrap()
            .unwrap()
            .status
    };
    assert_eq!(status(&peer), ChatStatus::NeedsYou);
    // Startup stops waiting chats, but not one that waits for this card.
    peer.store.write_blocking(chats::stop_all_active).unwrap();
    assert_eq!(status(&peer), ChatStatus::NeedsYou);

    let wait = peer
        .store
        .write_blocking(move |ctx| backends::release(ctx, chat))
        .unwrap();
    assert_eq!(wait.as_deref(), Some("{}"));
    assert_eq!(status(&peer), ChatStatus::Idle);
    assert_eq!(
        peer.store
            .write_blocking(move |ctx| backends::release(ctx, chat))
            .unwrap(),
        None,
        "a second answer finds nothing"
    );
    // A running chat can't hold one.
    peer.store
        .write_blocking(move |ctx| chats::set_status(ctx, chat, ChatStatus::Running, None))
        .unwrap();
    assert!(
        peer.store
            .write_blocking(move |ctx| backends::hold(ctx, chat, "{}"))
            .is_err()
    );
}

/// #418: a chat whose message is held for the card doesn't move, also when
/// the chat no longer works: the card would stay behind. Once the card is
/// gone it moves.
#[test]
fn a_held_message_keeps_its_chat_from_moving() {
    use aitvaras_store::moves;
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    peer.store
        .write_blocking(move |ctx| {
            backends::hold(ctx, chat, "{}")?;
            chats::set_status(ctx, chat, ChatStatus::Failed, None)
        })
        .unwrap();
    let freeze = || {
        peer.store.write_blocking(move |ctx| {
            let id = ctx.ids().new_uuid();
            moves::freeze(ctx, id, chat, "other")
        })
    };
    assert!(matches!(
        freeze(),
        Err(StoreError::Refused("Answer the waiting card first."))
    ));
    let record = peer.store.read(|c| chats::get(c, chat)).unwrap().unwrap();
    assert_eq!(record.status, ChatStatus::Failed, "not frozen");

    peer.store
        .write_blocking(move |ctx| backends::discard_wait(ctx, chat))
        .unwrap();
    assert_eq!(freeze().unwrap().status, ChatStatus::Moving);
}

#[test]
fn windows_are_remembered_per_agent_and_model() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    peer.store
        .write_blocking(|ctx| {
            backends::save_window(ctx, "codex", "gpt-x", 272_000)?;
            backends::save_window(ctx, "codex", "", 1)?;
            backends::save_window(ctx, "claude", "gpt-x", 0)
        })
        .unwrap();
    let window = |agent: &str, model: &str| {
        peer.store
            .read(|c| backends::window(c, agent, model))
            .unwrap()
    };
    assert_eq!(window("codex", "gpt-x"), Some(272_000));
    assert_eq!(window("claude", "gpt-x"), None);
    assert_eq!(window("codex", ""), None);
}

/// The chat's figures last, and another model starts with its own.
#[test]
fn a_chats_figures_belong_to_the_model_that_said_them() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    let shown = || {
        let read = |c: &rusqlite::Connection| meters::get(c, &chats::get(c, chat)?.unwrap());
        let meter = peer.store.read(read).unwrap();
        (meter.used, meter.window, meter.speed)
    };
    let report = |model: &'static str, context, speed| {
        let write = move |ctx: &mut aitvaras_store::WriteCtx<'_>| {
            meters::report(ctx, chat, ("claude", model), context, speed)
        };
        peer.store.write_blocking(write).unwrap();
    };
    let pick = |model: &'static str| {
        let write = move |ctx: &mut aitvaras_store::WriteCtx<'_>| {
            backends::pick(ctx, chat, "claude", model, "").map(|_| ())
        };
        peer.store.write_blocking(write).unwrap();
    };
    assert_eq!(shown(), (None, None, None), "rows, and no report");
    report("opus-x", Some((70, 100)), Some(42));
    report("opus-x", None, None);
    report("opus-x", Some((80, 100)), None);
    assert_eq!(shown(), (Some(80), Some(100), Some(42)));

    let save = |ctx: &mut aitvaras_store::WriteCtx<'_>| {
        backends::save_window(ctx, "claude", "large", 500)?;
        backends::save_window(ctx, "claude", "small", 50)
    };
    peer.store.write_blocking(save).unwrap();
    let learned = |ctx: &mut aitvaras_store::WriteCtx<'_>| {
        backends::save_window(ctx, "claude", "opus-x", 120)
    };
    peer.store.write_blocking(learned).unwrap();
    assert_eq!(shown(), (Some(80), Some(120), Some(42)), "a new launch");
    pick("large");
    assert_eq!(shown(), (Some(80), Some(500), None));
    pick("small");
    assert_eq!(shown(), (None, Some(50), None), "more than it has room for");
    report("small", None, Some(17));
    assert_eq!(shown(), (None, Some(50), Some(17)), "nothing of the other");
    report("small", Some((40, 50)), None);
    assert_eq!(shown(), (Some(40), Some(50), Some(17)));

    peer.store
        .write_blocking(move |ctx| meters::compacted(ctx, chat))
        .unwrap();
    assert_eq!(shown(), (None, Some(50), Some(17)));

    // Another agent was picked: its own size, and nothing of this one's.
    report("small", Some((40, 50)), None);
    peer.store
        .write_blocking(move |ctx| backends::pick(ctx, chat, "codex", "gpt-x", "").map(|_| ()))
        .unwrap();
    assert_eq!(shown(), (None, None, None));
    peer.store
        .write_blocking(|ctx| backends::save_window(ctx, "codex", "gpt-x", 500))
        .unwrap();
    assert_eq!(shown(), (None, Some(500), None), "a session of its own");
    let status = |status| {
        let write = move |ctx: &mut aitvaras_store::WriteCtx<'_>| {
            chats::set_status(ctx, chat, status, None)
        };
        peer.store.write_blocking(write).unwrap();
    };
    status(ChatStatus::Running);
    assert_eq!(
        shown(),
        (Some(40), Some(50), Some(17)),
        "its turn still runs"
    );

    // So it does when only the model changes, step after step.
    pick("large");
    report("small", Some((45, 50)), None);
    assert_eq!(shown(), (Some(45), Some(50), Some(17)));
    let launched = move |ctx: &mut aitvaras_store::WriteCtx<'_>| {
        meters::launched(ctx, chat, ("claude", "large"), Some(600))
    };
    peer.store.write_blocking(launched).unwrap();
    assert_eq!(shown(), (Some(45), Some(600), None), "the next one runs");

    // A launch that doesn't know its size still says what runs.
    let launched = |model: &'static str| {
        let write = move |ctx: &mut aitvaras_store::WriteCtx<'_>| {
            meters::launched(ctx, chat, ("claude", model), None)
        };
        peer.store.write_blocking(write).unwrap();
    };
    launched("opus-x");
    assert_eq!(shown(), (Some(45), Some(120), None));
    // What didn't fit into one that never ran isn't forgotten.
    report("opus-x", Some((70, 120)), None);
    launched("small");
    assert_eq!(shown(), (None, Some(50), None));
    launched("opus-x");
    assert_eq!(shown(), (Some(70), Some(120), None));
    // Saying the same again wakes nobody.
    let changes = peer.store.subscribe();
    launched("opus-x");
    assert!(changes.is_empty());
}

#[test]
fn a_backend_without_a_session_keeps_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    peer.store
        .write_blocking(move |ctx| {
            ctx.conn()
                .execute("UPDATE chats SET session = NULL", [])
                .map_err(StoreError::from)?;
            backends::pick(ctx, chat, "codex", "gpt-x", "")?;
            backends::apply(ctx, chat, 0, None).map(|_| ())
        })
        .unwrap();
    let claude = peer
        .store
        .read(|c| backends::parked_one(c, chat, "claude"))
        .unwrap()
        .unwrap();
    assert_eq!((claude.session, claude.seen), (None, 0));
}

#[test]
fn startup_stops_a_summary_turn_waiting_for_an_approval() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    let other = new_chat(&peer);
    peer.store
        .write_blocking(move |ctx| {
            backends::hold(ctx, chat, r#"{"queued":null,"summarizing_from":4}"#)?;
            backends::hold(ctx, other, r#"{"summarizing_from":4,"summary":"done"}"#)
        })
        .unwrap();
    let stopped = peer.store.write_blocking(chats::stop_all_active).unwrap();
    assert_eq!(stopped, vec![chat]);
    let status = |id| {
        peer.store
            .read(|c| chats::get(c, id))
            .unwrap()
            .unwrap()
            .status
    };
    assert_eq!(status(chat), ChatStatus::Stopped);
    assert_eq!(status(other), ChatStatus::NeedsYou);
}

//! Subchats: who stands under whom, the cap on their mode, and what survives
//! of them (#595).

#![allow(clippy::unwrap_used)]
mod common;

use aitvaras_model::conversation::{Message, Outcome, Status, Topic};
use aitvaras_model::{ChatId, Mode, ProjectId};
use aitvaras_store::chats::{self, ChatStatus, NewChat};
use aitvaras_store::subchats::{self, Ask, AskKind, ParentState, Post};
use aitvaras_store::{Store, StoreError, WriteCtx, conversation as mail, mirrors, moves, workers};
use uuid::Uuid;

const PROJECT: ProjectId = ProjectId::GENERAL;
const OTHER: &str = "bb";

fn chat(ctx: &mut WriteCtx<'_>, mode: Mode) -> Result<ChatId, StoreError> {
    let id = ChatId::new(ctx.ids());
    let mut new = NewChat::by_user(id, PROJECT, "claude", "Example");
    new.mode = Some(mode);
    chats::create(ctx, &new)?;
    Ok(id)
}

/// A parent in `parent` and its subchat in `child`, both here.
fn pair(store: &Store, parent: Mode, child: Mode) -> (ChatId, ChatId) {
    store
        .write_blocking(move |ctx| {
            ctx.ensure_general()?;
            let a = chat(ctx, parent)?;
            let b = chat(ctx, child)?;
            subchats::attach(ctx, b, a, None, None)?;
            Ok((a, b))
        })
        .unwrap()
}

/// A subchat here whose parent is on another device.
fn away(store: &Store, state: Option<ParentState>, child: Mode) -> (ChatId, ChatId) {
    store
        .write_blocking(move |ctx| {
            ctx.ensure_general()?;
            let a = ChatId::new(ctx.ids());
            let b = chat(ctx, child)?;
            subchats::attach(ctx, b, a, Some(OTHER), state.as_ref())?;
            Ok((a, b))
        })
        .unwrap()
}

fn mode(store: &Store, chat: ChatId) -> Mode {
    let now = store.now_ms();
    store
        .read(move |c| chats::get(c, chat))
        .unwrap()
        .unwrap()
        .at(now)
        .mode
}

fn posts(store: &Store) -> Vec<Post> {
    store
        .read(subchats::posts)
        .unwrap()
        .into_iter()
        .map(|waiting| waiting.post)
        .collect()
}

fn full(until_ms: u64, after: Mode) -> ParentState {
    ParentState {
        mode: Mode::FullAccess,
        until_ms: Some(until_ms),
        open: false,
        after,
        archived: false,
        restricted: false,
    }
}

#[test]
fn a_subchat_counts_only_up_to_its_parent_at_any_time() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let (a, b) = pair(&store, Mode::Auto, Mode::Auto);
    assert_eq!(mode(&store, b), Mode::Auto);
    store
        .write_blocking(move |ctx| chats::set_mode(ctx, a, Mode::Ask))
        .unwrap();
    assert_eq!(mode(&store, b), Mode::Ask);
    // More than the parent has can't be chosen.
    for more in [Mode::Auto, Mode::FullAccess] {
        assert!(
            store
                .write_blocking(move |ctx| chats::set_mode(ctx, b, more))
                .is_err()
        );
    }
    assert!(
        store
            .write_blocking(move |ctx| chats::set_full_access(ctx, b, true))
            .is_err()
    );
    // Its own choice is back with the parent's.
    store
        .write_blocking(move |ctx| chats::set_mode(ctx, a, Mode::Auto))
        .unwrap();
    assert_eq!(mode(&store, b), Mode::Auto);
}

#[test]
fn full_access_ends_with_the_parents_and_never_leaves_the_sandbox() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let (a, b) = pair(&store, Mode::Ask, Mode::Ask);
    let get = |id| store.read(move |c| chats::get(c, id)).unwrap().unwrap();
    store
        .write_blocking(move |ctx| {
            chats::set_full_access(ctx, a, false)?;
            // Without a limit of its own, still only as long as the parent.
            chats::set_full_access(ctx, b, true)
        })
        .unwrap();
    let (parent, child) = (get(a), get(b));
    assert_eq!(child.mode, Mode::FullAccess);
    assert!(!child.full_access_open);
    assert_eq!(child.full_access_until_ms, parent.full_access_until_ms);
    assert!(child.user_started && child.sandboxed() && child.sandboxed_in(Mode::FullAccess));
    assert!(!parent.sandboxed());
    // More time for the subchat alone isn't more than the parent has.
    store
        .write_blocking(move |ctx| chats::extend_full_access(ctx, b).map(drop))
        .unwrap();
    assert_eq!(get(b).full_access_until_ms, parent.full_access_until_ms);
    store
        .write_blocking(move |ctx| chats::turn_off_full_access(ctx, a))
        .unwrap();
    assert_eq!(get(b).own_mode, Mode::Ask);
    // It doesn't come back with the parent's next one.
    store
        .write_blocking(move |ctx| chats::set_full_access(ctx, a, true))
        .unwrap();
    assert_eq!(get(b).mode, Mode::Ask);
}

/// Attack: the parent's Full access ends while its device sleeps.
#[test]
fn a_far_parents_full_access_ends_by_the_clock_here() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let store = &peer.store;
    let until = store.now_ms() + 5_000;
    let (_, b) = away(store, Some(full(until, Mode::Ask)), Mode::Auto);
    store
        .write_blocking(move |ctx| chats::set_full_access(ctx, b, false))
        .unwrap();
    let record = store.read(|c| chats::get(c, b)).unwrap().unwrap();
    assert_eq!(record.mode, Mode::FullAccess);
    assert_eq!(record.full_access_until_ms, Some(until));
    assert!(record.full_access_ended(until));
    let after = ChatId::from_slice(b.as_bytes()).unwrap();
    // Its own mode before was Auto; the parent goes back to Ask.
    let ended = chats::ChatRecord {
        mode: record.mode_after_full_access(),
        ..record
    };
    assert_eq!(ended.clone().at(until - 1).mode, Mode::Auto);
    assert_eq!(ended.at(until).mode, Mode::Ask, "{after}");
}

#[test]
fn a_parent_nothing_is_known_about_counts_as_ask() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let (a, b) = away(&store, None, Mode::Auto);
    assert_eq!(mode(&store, b), Mode::Ask);
    let heard = |parent, state| {
        store
            .write_blocking(move |ctx| subchats::heard(ctx, b, parent, OTHER, &state, true))
            .unwrap()
    };
    // Full access without an end, and one after which nothing is known.
    assert!(heard(
        a,
        ParentState {
            until_ms: None,
            ..full(0, Mode::FullAccess)
        }
    ));
    assert_eq!(mode(&store, b), Mode::Ask);
    let auto = ParentState {
        mode: Mode::Auto,
        ..full(0, Mode::Auto)
    };
    // Attack: another chat claims to be the parent.
    let stranger = ChatId::from_slice(&[7; 16]).unwrap();
    assert!(!heard(stranger, auto));
    assert_eq!(mode(&store, b), Mode::Ask);
    assert!(heard(a, auto));
    assert_eq!(mode(&store, b), Mode::Auto);
}

/// Attack: a subchat starts a subchat.
#[test]
fn there_is_one_level() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let (a, b) = pair(&store, Mode::Auto, Mode::Auto);
    store
        .write_blocking(move |ctx| {
            let c = chat(ctx, Mode::Ask)?;
            assert!(subchats::attach(ctx, c, b, None, None).is_err());
            assert!(subchats::attach(ctx, a, c, None, None).is_err());
            assert!(workers::stage(ctx, b, c, "{}".into()).is_err());
            workers::stage(ctx, a, c, "{}".into())
        })
        .unwrap();
}

#[test]
fn eight_cards_wait_at_most() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let (a, _) = pair(&store, Mode::Auto, Mode::Auto);
    store
        .write_blocking(move |ctx| {
            for n in 0..9 {
                let id = ChatId::new(ctx.ids());
                let card = format!(r#"{{"state":"draft","n":{n}}}"#);
                assert_eq!(workers::stage(ctx, a, id, card).is_ok(), n < 8);
            }
            assert_eq!(workers::cards(ctx.conn(), a)?.len(), 8);
            Ok(())
        })
        .unwrap();
}

/// Attack: the parent is deleted. Nobody gets more rights by it.
#[test]
fn deleting_the_parent_leaves_the_lower_mode_and_the_sandbox() {
    for (own, parent, left) in [
        (Mode::Auto, Mode::Ask, Mode::Ask),
        (Mode::Ask, Mode::Auto, Mode::Ask),
        (Mode::Auto, Mode::Auto, Mode::Auto),
    ] {
        for full_access in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let store = common::open(dir.path(), 1).store;
            let (a, b) = pair(&store, parent, Mode::Ask);
            store
                .write_blocking(move |ctx| {
                    chats::set_full_access(ctx, a, true)?;
                    chats::set_mode(ctx, b, own)?;
                    if full_access {
                        chats::set_full_access(ctx, b, true)?;
                    } else {
                        chats::set_mode(ctx, a, parent)?;
                    }
                    mirrors::delete_own(ctx, a)
                })
                .unwrap();
            let record = store.read(|c| chats::get(c, b)).unwrap().unwrap();
            assert_eq!(record.own_mode, left, "{own:?} under {parent:?}");
            assert_eq!(record.parent, None);
            assert!(!record.full_access_open && record.full_access_until_ms.is_none());
            assert!(posts(&store).is_empty());
        }
    }
}

#[test]
fn a_report_survives_its_subchat() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let (a, b) = pair(&store, Mode::Auto, Mode::Auto);
    store
        .write_blocking(move |ctx| {
            assert!(subchats::report(
                ctx,
                b,
                Outcome::Finished,
                "Done".into(),
                true
            )?);
            // Delivered, not read yet.
            let first = subchats::posts(ctx.conn())?.remove(0);
            let Post::Message { message } = first.post else {
                panic!("a message")
            };
            mail::insert(ctx, a, 0, &message)?;
            subchats::posted(ctx, first.id)?;
            subchats::report(ctx, b, Outcome::Failed, "Later".into(), true)?;
            mirrors::delete_own(ctx, b)?;
            let read = mail::find(ctx.conn(), a, message.id)?.unwrap().1;
            assert_eq!(read.status, Status::Delivered);
            assert!(mail::allowed(ctx.conn(), &read)?);
            let mut length = 1;
            for waiting in subchats::posts(ctx.conn())? {
                let Post::Message { message } = waiting.post else {
                    panic!("a message")
                };
                assert_eq!(mail::insert(ctx, a, length, &message)?, Status::Delivered);
                length += 1;
            }
            assert_eq!(length, 3, "the later one and the deletion");
            Ok(())
        })
        .unwrap();
}

#[test]
fn an_archived_parent_keeps_its_mail_and_an_archived_subchat_gets_none() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let (a, b) = pair(&store, Mode::Auto, Mode::Auto);
    store
        .write_blocking(move |ctx| {
            let up = send(ctx, b, a)?;
            chats::set_archived(ctx, a, true)?;
            assert_eq!(status(ctx, b, up)?, Status::Queued);
            let down = send(ctx, a, b)?;
            chats::set_archived(ctx, b, true)?;
            assert_eq!(status(ctx, a, down)?, Status::Failed);
            let Post::Message { message } = &subchats::posts(ctx.conn())?[0].post else {
                panic!("a message")
            };
            let topic = Topic::Report {
                outcome: Outcome::Archived,
            };
            assert_eq!(message.draft.topic, Some(topic));
            Ok(())
        })
        .unwrap();
}

fn send(ctx: &mut WriteCtx<'_>, from: ChatId, to: ChatId) -> Result<Uuid, StoreError> {
    let message = Message {
        id: ctx.ids().new_uuid(),
        project: PROJECT,
        source: from,
        draft: serde_json::from_value(
            serde_json::json!({"chat": to, "kind": "request", "text": "Hi", "replyTo": null}),
        )?,
        permission: mail::permission(ctx.conn(), PROJECT, from, to, None)?.unwrap(),
        status: Status::Queued,
        reported: false,
        dispatched: false,
    };
    chats::set_status(ctx, from, ChatStatus::Running, None)?;
    let rows = chats::get(ctx.conn(), from)?.unwrap().rows;
    mail::insert(ctx, from, rows, &message)?;
    chats::set_status(ctx, from, ChatStatus::Idle, None)?;
    Ok(message.id)
}

fn status(ctx: &WriteCtx<'_>, chat: ChatId, id: Uuid) -> Result<Status, StoreError> {
    Ok(mail::find(ctx.conn(), chat, id)?.unwrap().1.status)
}

/// Attack: a chat that isn't a subchat sends a report.
#[test]
fn only_a_subchat_reports() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let (a, b) = pair(&store, Mode::Auto, Mode::Auto);
    store
        .write_blocking(move |ctx| {
            subchats::report(ctx, b, Outcome::Finished, "Done".into(), true)?;
            let Post::Message { message } = subchats::posts(ctx.conn())?.remove(0).post else {
                panic!("a message")
            };
            let other = chat(ctx, Mode::Ask)?;
            let forged = Message {
                source: other,
                ..message.clone()
            };
            assert!(mail::insert(ctx, a, 0, &forged).is_err());
            // Nor does the parent send one down.
            let mut down = message;
            down.source = a;
            down.draft.chat = b;
            assert!(mail::insert(ctx, b, 0, &down).is_err());
            assert!(!subchats::report(
                ctx,
                other,
                Outcome::Failed,
                "x".into(),
                true
            )?);
            Ok(())
        })
        .unwrap();
}

#[test]
fn the_first_answer_to_an_ask_counts() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let (a, b) = pair(&store, Mode::Auto, Mode::Auto);
    store
        .write_blocking(move |ctx| {
            let ask = ctx.ids().new_uuid();
            assert!(subchats::ask(
                ctx,
                b,
                ask,
                AskKind::Question,
                "Which?".into()
            )?);
            assert!(subchats::with_parent(ctx.conn(), b, ask)?);
            let until = ctx.now_ms() + subchats::ASK_MS;
            assert!(subchats::overdue(ctx.conn(), until - 1)?.is_empty());
            assert_eq!(subchats::overdue(ctx.conn(), until)?, [(b, ask)]);
            let mine = Ask {
                ask,
                chat: a,
                other: b,
                kind: AskKind::Question,
                until_ms: None,
            };
            subchats::open_ask(ctx, &mine)?;
            // Not read: it stays for the next turn.
            subchats::pass_on_open(ctx, a, false)?;
            assert_eq!(subchats::asks(ctx.conn(), a)?.len(), 1);
            subchats::pass_on_open(ctx, a, true)?;
            assert!(subchats::asks(ctx.conn(), a)?.is_empty());
            assert!(!subchats::settle(ctx, &mine, Post::PassOn { ask })?);
            assert!(subchats::close_ask(ctx, b, ask)?);
            assert!(!subchats::close_ask(ctx, b, ask)?);
            Ok(())
        })
        .unwrap();
    assert!(matches!(posts(&store)[1], Post::PassOn { .. }));
}

#[test]
fn a_moved_parent_leaves_its_cap_behind() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let (a, b) = pair(&store, Mode::Ask, Mode::Ask);
    store
        .write_blocking(move |ctx| {
            chats::set_full_access(ctx, a, true)?;
            chats::set_full_access(ctx, b, true)?;
            chats::turn_off_full_access(ctx, a)?;
            let moving = Uuid::new_v4();
            assert!(moves::freeze(ctx, Uuid::new_v4(), b, OTHER).is_err());
            moves::freeze(ctx, moving, a, OTHER)?;
            assert!(moves::commit(ctx, moving, OTHER)?);
            let parent = chats::get(ctx.conn(), b)?.unwrap().parent.unwrap();
            assert_eq!(parent.device.as_deref(), Some(OTHER));
            assert_eq!(parent.state.mode, Mode::Ask);
            let child = chats::get(ctx.conn(), b)?.unwrap();
            assert_eq!(child.own_mode, Mode::Ask, "its own ended too");
            Ok(())
        })
        .unwrap();
}

/// A device that lost the yes to use this one takes rights away only (D35),
/// at any time: what was known to end still ends.
#[test]
fn a_lowered_state_never_gives_more() {
    let mut states = Vec::new();
    for restricted in [false, true] {
        for after in [Mode::Ask, Mode::Auto] {
            for until in [3, 100, 200] {
                states.push(ParentState {
                    restricted,
                    ..full(until, after)
                });
            }
            for mode in [after, Mode::FullAccess] {
                states.push(ParentState {
                    mode,
                    until_ms: None,
                    open: mode == Mode::FullAccess,
                    restricted,
                    ..full(0, after)
                });
            }
        }
    }
    for known in &states {
        for word in &states {
            let next = known.lowered(word, 5);
            for at in [5, 99, 101, 199, 201, u64::MAX] {
                let limit = next.mode_at(at);
                assert_ne!(limit, Mode::FullAccess);
                for state in [known, word] {
                    let most = state.mode_at(at);
                    assert_eq!(
                        subchats::lower(limit, most),
                        limit,
                        "{known:?} {word:?} {at}"
                    );
                }
            }
            assert_eq!(next.restricted, known.restricted || word.restricted);
        }
    }
}

/// What it said meanwhile counts once it may use this device again.
#[test]
fn a_device_that_gets_the_yes_back_is_heard_in_full() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let ask = ParentState {
        restricted: false,
        ..ParentState::UNKNOWN
    };
    let (a, b) = away(&store, Some(ask), Mode::Auto);
    let auto = ParentState {
        mode: Mode::Auto,
        after: Mode::Auto,
        ..ask
    };
    store
        .write_blocking(move |ctx| {
            ctx.accept_device(OTHER, None, "", false)?;
            assert!(subchats::heard(ctx, b, a, OTHER, &auto, false)?);
            assert_eq!(chats::get(ctx.conn(), b)?.unwrap().mode, Mode::Ask);
            ctx.set_access("aa", None, OTHER, true, None)?;
            assert_eq!(chats::get(ctx.conn(), b)?.unwrap().mode, Mode::Auto);
            Ok(())
        })
        .unwrap();
}

/// Only a request that waits makes the word about the end wake the parent.
#[test]
fn a_request_a_report_answered_wakes_nobody() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let (a, b) = pair(&store, Mode::Auto, Mode::Auto);
    store
        .write_blocking(move |ctx| {
            let arrives = |ctx: &mut WriteCtx<'_>| -> Result<Uuid, StoreError> {
                let id = send(ctx, a, b)?;
                let (_, mut message) = mail::find(ctx.conn(), a, id)?.unwrap();
                (message.status, message.dispatched) = (Status::Delivered, true);
                let length = chats::get(ctx.conn(), b)?.unwrap().rows;
                mail::insert(ctx, b, length, &message)?;
                Ok(id)
            };
            let reads = |ctx: &mut WriteCtx<'_>, id: Uuid| -> Result<(), StoreError> {
                let (_, message) = mail::find(ctx.conn(), b, id)?.unwrap();
                mail::advance(ctx, b, &message, Status::Received, false)?;
                Ok(())
            };
            let first = arrives(ctx)?;
            assert!(subchats::owes_answer(ctx.conn(), b)?, "not read");
            reads(ctx, first)?;
            assert!(subchats::owes_answer(ctx.conn(), b)?, "read in this turn");
            // One more comes during the turn and is read in the next.
            let second = arrives(ctx)?;
            let rows = chats::get(ctx.conn(), b)?.unwrap().rows;
            let said = r#"{"row":"assistant","item":"i","text":"Done","commentary":false}"#;
            chats::write_rows(ctx, b, &[(rows + 1, said.into())])?;
            subchats::answered(ctx, b)?;
            reads(ctx, second)?;
            assert!(subchats::owes_answer(ctx.conn(), b)?, "the second");
            subchats::answered(ctx, b)?;
            assert!(!subchats::owes_answer(ctx.conn(), b)?, "both answered");
            Ok(())
        })
        .unwrap();
}

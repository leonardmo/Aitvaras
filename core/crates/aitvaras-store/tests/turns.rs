//! The turn flow's store pieces (chat.md, #202): the queue and the
//! Continue/Retry journal.

#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::chats::{self, NewChat};
use aitvaras_store::turns::{self, AttemptKind, TriggerKind};
use aitvaras_store::{StoreError, WriteCtx};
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
                    model: String::new(),
                    effort: String::new(),
                },
            )
        })
        .unwrap();
    id
}

fn write<T: Send + 'static>(
    peer: &Peer,
    f: impl FnOnce(&mut WriteCtx<'_>) -> Result<T, StoreError> + Send + 'static,
) -> Result<T, StoreError> {
    peer.store.write_blocking(f)
}

fn texts(peer: &Peer, chat: ChatId) -> Vec<String> {
    peer.store
        .read(|c| turns::queue(c, chat))
        .unwrap()
        .into_iter()
        .map(|q| q.text)
        .collect()
}

/// Review of #216: the queue reads the next message, then sends it in a
/// later write. A message the user started editing in between stays, and
/// so does everything behind it.
#[test]
fn a_message_held_after_it_was_read_does_not_go_out() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    let a = write(&peer, move |ctx| turns::enqueue(ctx, chat, "a")).unwrap();
    let b = write(&peer, move |ctx| turns::enqueue(ctx, chat, "b")).unwrap();
    let next = peer.store.read(|c| turns::next_ready(c, chat)).unwrap();
    assert_eq!(next.map(|q| q.id), Some(a));

    write(&peer, move |ctx| turns::set_held(ctx, chat, a, true)).unwrap();
    assert!(!write(&peer, move |ctx| turns::dequeue_ready(ctx, chat, a, "a")).unwrap());
    assert!(!write(&peer, move |ctx| turns::dequeue_ready(ctx, chat, b, "b")).unwrap());
    assert_eq!(texts(&peer, chat), ["a", "b"]);

    write(&peer, move |ctx| turns::set_held(ctx, chat, a, false)).unwrap();
    assert!(
        !write(&peer, move |ctx| turns::dequeue_ready(ctx, chat, b, "b")).unwrap(),
        "b is behind a"
    );
    assert!(write(&peer, move |ctx| turns::dequeue_ready(ctx, chat, a, "a")).unwrap());
    assert!(
        !write(&peer, move |ctx| turns::dequeue_ready(ctx, chat, a, "a")).unwrap(),
        "gone"
    );
    assert_eq!(texts(&peer, chat), ["b"]);

    // Send now names its message, and also leaves one being edited.
    write(&peer, move |ctx| turns::set_held(ctx, chat, b, true)).unwrap();
    assert!(!write(&peer, move |ctx| turns::dequeue_unheld(ctx, chat, b)).unwrap());
    write(&peer, move |ctx| turns::set_held(ctx, chat, b, false)).unwrap();
    assert!(write(&peer, move |ctx| turns::dequeue_unheld(ctx, chat, b)).unwrap());
    assert!(texts(&peer, chat).is_empty());
}

/// A second attempt for the same stopped row is refused and changes
/// nothing: the row's auto-continue stays.
#[test]
fn a_second_attempt_for_a_row_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    write(&peer, move |ctx| {
        turns::journal(ctx, chat, 3, AttemptKind::Continue)
    })
    .unwrap();
    write(&peer, move |ctx| {
        turns::add_trigger(
            ctx,
            chat,
            &TriggerKind::AutoContinue { after_seq: 5 },
            Some(1),
        )
    })
    .unwrap();
    assert!(matches!(
        write(&peer, move |ctx| turns::journal(
            ctx,
            chat,
            3,
            AttemptKind::Retry
        )),
        Err(StoreError::Refused(_))
    ));
    assert_eq!(
        peer.store.read(|c| turns::attempt(c, chat, 3)).unwrap(),
        Some(AttemptKind::Continue)
    );
    assert_eq!(
        peer.store
            .read(|c| turns::chat_triggers(c, chat))
            .unwrap()
            .len(),
        1
    );
}

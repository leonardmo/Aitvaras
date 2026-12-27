//! The user's word on restricted chats, here and from another device
//! (local-models.md, "Restricted chats").
use super::*;
use aitvaras_model::conversation::Status;
use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::chats::{self, NewChat};
use aitvaras_store::restricted;
use aitvaras_store::{approvals, conversation as mail};

#[path = "../common/conversation.rs"]
mod conversation_common;
use conversation_common::conversation_send;

/// Two chats on local models, the first one restricted.
async fn two_chats(peer: &Peer) -> [ChatId; 2] {
    peer.launcher
        .counts_local
        .store(true, std::sync::atomic::Ordering::SeqCst);
    peer.core
        .store()
        .write(|ctx| {
            let chats = [0; 2].map(|_| ChatId::new(ctx.ids()));
            for (chat, title) in chats.into_iter().zip(["Clinic", "Garden"]) {
                let new = NewChat::by_user(chat, ProjectId::GENERAL, "pi", title);
                chats::create(ctx, &new)?;
            }
            restricted::restrict(ctx, chats[0])?;
            Ok(chats)
        })
        .await
        .unwrap()
}

/// The chat that would get the message has web access. The message waits for
/// the user's yes, and after their no it fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_from_a_restricted_chat_waits_for_the_users_yes() {
    for yes in [true, false] {
        let (server, mac, _net) = pair(None, Duration::from_secs(60)).await;
        let [source, target] = two_chats(&server).await;
        let store = server.core.store().clone();
        let message = conversation_send(&store, source, target, ProjectId::GENERAL).await;
        let cards = || store.read(approvals::pending).unwrap();
        eventually("the question", || cards().len() == 1).await;
        let there = |chat| store.read(|c| mail::find(c, chat, message.id)).unwrap();
        assert!(there(target).is_none());
        assert_eq!(there(source).unwrap().1.status, Status::Queued);
        let mark = || store.read(|c| restricted::mark(c, target)).unwrap();
        assert!(!mark().restricted);

        // Any of the user's devices can answer.
        let card = cards().pop().unwrap().id.to_string();
        let remote = mac.core.on(&device(1).to_hex()).unwrap();
        if yes {
            remote.approve(&card, false).await.unwrap();
            eventually("the message", || there(target).is_some()).await;
        } else {
            remote.deny(&card, None).await.unwrap();
            eventually("the failure", || {
                there(source).unwrap().1.status == Status::Failed
            })
            .await;
            assert!(there(target).is_none());
        }
        assert_eq!((mark().restricted, mark().web), (yes, Some(yes)));
    }
}

/// The user lifts a mark from another of their devices. Without access that
/// device can't.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_device_with_access_lifts_a_mark() {
    let (server, mac, _net) = pair(None, Duration::from_secs(60)).await;
    let [chat, _] = two_chats(&server).await;
    let remote = mac.core.on(&device(1).to_hex()).unwrap();
    // A subscription ends with the access, so each look opens its own.
    let shown = async |restricted| {
        let rows = ChatsMirror::new();
        let _rows = remote.subscribe_chats(rows.clone());
        let id = chat.to_string();
        rows.deliveries
            .until(|| {
                rows.get(&id)
                    .is_some_and(|row| row.restricted == restricted)
            })
            .await;
    };
    shown(true).await;
    let restricted = || {
        let mark = server.core.store().read(|c| restricted::mark(c, chat));
        mark.unwrap().restricted
    };
    let allow = async |allowed| {
        let id = device(2).to_hex();
        server
            .core
            .set_device_access(&id, allowed, None)
            .await
            .unwrap();
    };
    allow(false).await;
    assert!(remote.lift_restriction(&chat.to_string()).await.is_err());
    assert!(restricted());
    allow(true).await;
    remote.lift_restriction(&chat.to_string()).await.unwrap();
    assert!(!restricted());
    shown(false).await;
}

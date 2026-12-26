//! A restricted chat moves only with its mark (local-models.md,
//! "Restricted chats").
use super::*;
use aitvaras_store::restricted::{self, Mark};

async fn marked_chat(mac: &Peer, project: &str) -> String {
    let chat = chat_on(mac, project).await;
    let id: ChatId = chat.parse().unwrap();
    mac.store()
        .write(move |ctx| {
            ctx.conn().execute(
                "UPDATE chats SET web_answer = 1 WHERE id = ?1",
                [id.as_bytes().as_slice()],
            )?;
            restricted::restrict(ctx, id)
        })
        .await
        .unwrap();
    chat
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_moved_chat_keeps_its_mark_and_still_refuses_a_cloud_model() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = marked_chat(&mac, &project).await;
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(|| server.owns(&chat) && !server.arriving(&chat)).await;
    let mark = server
        .store()
        .read(|conn| restricted::mark(conn, chat.parse().unwrap()))
        .unwrap();
    assert_eq!(
        mark,
        Mark {
            restricted: true,
            web: Some(true)
        }
    );
    let sent = server.core.send_message(&chat, "go on").await;
    assert!(sent.unwrap_err().to_string().contains("local"));
    assert_eq!(server.launcher.launched(), 0);
}

/// A device from before restricted chats can't read this offer, so the chat
/// stays where it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restricted_chat_is_only_offered_as_one() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = marked_chat(&mac, &project).await;
    mac.mesh.fail("restrictedMoveOffer", false, 1);
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap_err();
    assert!(mac.owns(&chat) && !server.owns(&chat));
    let seen = mac.mesh.seen.lock().unwrap().join("\n");
    assert!(!seen.contains("\"type\":\"moveOffer\""));
    assert_eq!(mac.status(&chat), Some(chats::ChatStatus::Idle));
}

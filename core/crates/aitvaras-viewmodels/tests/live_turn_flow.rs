//! The live check of #202: a Claude Code chat and a Codex chat, with the
//! real CLIs on the cheapest models, queue a message during a turn, pause
//! the queue on Stop, Continue once from a double click with the queue still
//! paused, send the queued message on Resume, and Retry a stopped turn.
//!
//! Usage limits and wake-ups can't be brought about on demand; recorded
//! and scripted tests cover them (`aitvaras-chat/tests/turn_flow.rs`).
//!
//! Spends a little usage, so it's ignored by default. It runs the
//! recording profile's CLI homes (docs/TESTING.md, "Re-recording agent
//! fixtures"):
//!
//! ```sh
//! cargo test -p aitvaras-viewmodels --test live_turn_flow -- --ignored --nocapture
//! ```
#![allow(clippy::unwrap_used, clippy::print_stdout)]

mod live_common;

use std::time::Duration;

use aitvaras_agents::transcript::Row;
use aitvaras_chat::CONTINUE_TEXT;
use aitvaras_mesh::MemoryNetwork;
use aitvaras_model::ChatId;
use aitvaras_store::chats::{self, ChatStatus};
use aitvaras_store::turns;
use aitvaras_viewmodels::{ChatAgent, ChatMode, TurnAction};
use live_common::{Peer, TURN, last_answer, peer, status, until};

/// Long enough that the turn still runs when the test queues and stops.
const LONG: &str = "Write the numbers from one to two hundred in words, one per line. \
                    Nothing else.";
const QUEUED: &str = "Reply with exactly this and nothing else: QUEUED-OK";

fn id(chat: &str) -> ChatId {
    chat.parse().unwrap()
}

fn user_texts(peer: &Peer, chat: &str) -> Vec<String> {
    peer.core
        .store()
        .read(|c| chats::range(c, id(chat), 1, u64::MAX >> 2))
        .unwrap()
        .into_iter()
        .filter_map(|r| match serde_json::from_str(&r.json) {
            Ok(Row::User { text, .. }) => Some(text),
            _ => None,
        })
        .collect()
}

fn queued(peer: &Peer, chat: &str) -> usize {
    peer.core
        .store()
        .read(|c| turns::queue(c, id(chat)))
        .unwrap()
        .len()
}

fn last_seq(peer: &Peer, chat: &str) -> u64 {
    peer.core
        .store()
        .read(|c| chats::get(c, id(chat)))
        .unwrap()
        .unwrap()
        .rows
}

async fn running_a_while(peer: &Peer, chat: &str) {
    until("the turn runs", TURN, || {
        status(peer, chat) == Some(ChatStatus::Running)
    })
    .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        status(peer, chat),
        Some(ChatStatus::Running),
        "the turn should still run"
    );
}

async fn stop(peer: &Peer, chat: &str) {
    peer.core.stop_chat(chat).await.unwrap();
    until("the turn stops", TURN, || {
        status(peer, chat) == Some(ChatStatus::Stopped)
    })
    .await;
}

async fn turn_flow(agent: ChatAgent) {
    let net = MemoryNetwork::new();
    let mac = peer(&net, "Mac").await;
    let project = mac.core.create_project("Live").await.unwrap().id;
    let folder = mac.dir.path().join("live");
    std::fs::create_dir_all(&folder).unwrap();
    mac.core
        .set_project_folder(&project, Some(folder.to_string_lossy().into()))
        .await
        .unwrap();

    // Queue during a turn; Stop pauses the queue.
    let chat = mac
        .core
        .start_chat_in_mode(&project, agent, LONG, ChatMode::Ask)
        .await
        .unwrap();
    running_a_while(&mac, &chat).await;
    mac.core.send_message(&chat, QUEUED).await.unwrap();
    assert_eq!(queued(&mac, &chat), 1, "queued behind the running turn");
    stop(&mac, &chat).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(queued(&mac, &chat), 1, "a stopped turn pauses the queue");
    assert_eq!(status(&mac, &chat), Some(ChatStatus::Stopped));

    // A double-clicked Continue sends once and runs only that turn; the
    // queue stays paused until Resume (#324).
    let after_seq = last_seq(&mac, &chat);
    let (a, b) = tokio::join!(
        mac.core
            .turn_action(&chat, TurnAction::Continue { after_seq }),
        mac.core
            .turn_action(&chat, TurnAction::Continue { after_seq })
    );
    a.unwrap();
    b.unwrap();
    until("the continued turn ended", TURN * 2, || {
        status(&mac, &chat) == Some(ChatStatus::Idle)
    })
    .await;
    // Time for a queue that wrongly goes on.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(queued(&mac, &chat), 1, "Continue leaves the queue paused");
    assert_eq!(status(&mac, &chat), Some(ChatStatus::Idle));
    mac.core
        .turn_action(&chat, TurnAction::Resume)
        .await
        .unwrap();
    until("the queued message went out", TURN * 2, || {
        queued(&mac, &chat) == 0
            && status(&mac, &chat) == Some(ChatStatus::Idle)
            && user_texts(&mac, &chat).last().map(String::as_str) == Some(QUEUED)
    })
    .await;
    let answer = last_answer(&mac, &chat);
    println!("{agent:?} answered the queued message: {answer}");
    assert!(answer.contains("QUEUED-OK"), "{answer}");
    assert_eq!(user_texts(&mac, &chat), [LONG, CONTINUE_TEXT, QUEUED]);

    // Retry a stopped turn: the original message again.
    mac.core.send_message(&chat, LONG).await.unwrap();
    running_a_while(&mac, &chat).await;
    stop(&mac, &chat).await;
    let after_seq = last_seq(&mac, &chat);
    mac.core
        .turn_action(&chat, TurnAction::Retry { after_seq })
        .await
        .unwrap();
    running_a_while(&mac, &chat).await;
    stop(&mac, &chat).await;
    assert_eq!(
        user_texts(&mac, &chat),
        [LONG, CONTINUE_TEXT, QUEUED, LONG, LONG]
    );
    mac.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: runs Claude Code on the cheapest model"]
async fn a_claude_code_chat_queues_continues_and_retries() {
    turn_flow(ChatAgent::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: runs Codex on the cheapest model"]
async fn a_codex_chat_queues_continues_and_retries() {
    turn_flow(ChatAgent::Codex).await;
}

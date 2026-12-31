//! The live check of #202: a Claude Code chat and a Codex chat, with the
//! real CLIs on the cheapest models, queue a message during a turn, pause
//! the queue on Stop, Continue once from a double click with the queue still
//! paused, send the queued message on Resume, and Retry a stopped turn.
//!
//! A second check sends messages into running turns: during a command, while
//! the agent writes, and right before Stop. Each arrives exactly once.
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
use aitvaras_viewmodels::{ChatAgent, ChatMode, SendTiming, TurnAction};
use live_common::{Peer, TURN, last_answer, peer, status, until};

/// Long enough that the turn still runs when the test queues and stops.
const LONG: &str = "Write the numbers from one to three hundred in words, one per line. \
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
    // Not longer: a small model writes 300 lines in a few seconds.
    tokio::time::sleep(Duration::from_secs(1)).await;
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
    mac.core
        .send_message_at(&chat, QUEUED, &[], SendTiming::AfterTurn)
        .await
        .unwrap();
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

/// How often the user's message `text` is in the chat: as a row, and as a
/// row inside a turn that ran.
fn arrived(peer: &Peer, chat: &str, text: &str) -> (usize, usize) {
    let rows: Vec<bool> = peer
        .core
        .store()
        .read(|c| chats::range(c, id(chat), 1, u64::MAX >> 2))
        .unwrap()
        .into_iter()
        .filter_map(|r| match serde_json::from_str(&r.json) {
            Ok(Row::User {
                text: row,
                into_turn,
                ..
            }) if row == text => Some(into_turn),
            _ => None,
        })
        .collect();
    (rows.len(), rows.iter().filter(|into| **into).count())
}

/// A chat whose agent runs `sleep 12` and then answers.
async fn at_a_command(peer: &Peer, project: &str, agent: ChatAgent) -> String {
    const COMMAND: &str = "Run the shell command `sleep 12` in the foreground, once, and wait \
                           for it. Then reply with one line that has COMMAND-OK in it.";
    let chat = peer
        .core
        .start_chat_in_mode(project, agent, COMMAND, ChatMode::Auto)
        .await
        .unwrap();
    until("the command runs", TURN, || {
        peer.core
            .store()
            .read(|c| chats::range(c, id(&chat), 1, u64::MAX >> 2))
            .unwrap()
            .iter()
            .any(|r| r.json.contains("sleep 12") && r.json.contains("running"))
    })
    .await;
    chat
}

async fn into_turn(agent: ChatAgent) {
    let net = MemoryNetwork::new();
    let mac = peer(&net, "Mac").await;
    let project = mac.core.create_project("Live").await.unwrap().id;
    let folder = mac.dir.path().join("live");
    std::fs::create_dir_all(&folder).unwrap();
    mac.core
        .set_project_folder(&project, Some(folder.to_string_lossy().into()))
        .await
        .unwrap();
    let ended =
        |chat: &str| status(&mac, chat) == Some(ChatStatus::Idle) && queued(&mac, chat) == 0;

    // During a command: the same turn answers it.
    const ADDED: &str = "One more thing: that line must have STEERED-OK in it too.";
    let chat = at_a_command(&mac, &project, agent).await;
    mac.core
        .send_message_at(&chat, ADDED, &[], SendTiming::IntoTurn)
        .await
        .unwrap();
    until("the turn ended", TURN * 2, || ended(&chat)).await;
    let answer = last_answer(&mac, &chat);
    println!("{agent:?} answered during the command: {answer}");
    assert!(answer.contains("STEERED-OK"), "{answer}");
    assert_eq!(arrived(&mac, &chat, ADDED), (1, 1));

    // While it writes: read in this turn or the next one, once.
    mac.core.send_message(&chat, LONG).await.unwrap();
    running_a_while(&mac, &chat).await;
    mac.core
        .send_message_at(&chat, QUEUED, &[], SendTiming::IntoTurn)
        .await
        .unwrap();
    until("both were answered", TURN * 2, || {
        ended(&chat) && last_answer(&mac, &chat).contains("QUEUED-OK")
    })
    .await;
    println!(
        "{agent:?} while writing: {:?}",
        arrived(&mac, &chat, QUEUED)
    );
    assert_eq!(arrived(&mac, &chat, QUEUED).0, 1);

    // Right before Stop: nothing goes on by itself, and it isn't lost.
    const LAST: &str = "Reply with exactly: AFTER-STOP";
    mac.core.send_message(&chat, LONG).await.unwrap();
    running_a_while(&mac, &chat).await;
    mac.core
        .send_message_at(&chat, LAST, &[], SendTiming::IntoTurn)
        .await
        .unwrap();
    stop(&mac, &chat).await;
    let rows = last_seq(&mac, &chat);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(status(&mac, &chat), Some(ChatStatus::Stopped));
    assert_eq!(last_seq(&mac, &chat), rows, "no agent went on");
    let (sent, _) = arrived(&mac, &chat, LAST);
    println!(
        "{agent:?} before Stop: sent {sent}, waits {}",
        queued(&mac, &chat)
    );
    assert_eq!(sent + queued(&mac, &chat), 1);
    mac.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: runs Claude Code on the cheapest model"]
async fn claude_code_takes_messages_into_a_running_turn() {
    into_turn(ChatAgent::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: runs Codex on the cheapest model"]
async fn codex_takes_messages_into_a_running_turn() {
    into_turn(ChatAgent::Codex).await;
}

/// Claude Code gives a message back, and drops one whose ID it has seen. So
/// what the user changed must still reach it, in the same turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: runs Claude Code on the cheapest model"]
async fn claude_code_reads_an_edited_message() {
    let net = MemoryNetwork::new();
    let mac = peer(&net, "Mac").await;
    let project = mac.core.create_project("Live").await.unwrap().id;
    let folder = mac.dir.path().join("live");
    std::fs::create_dir_all(&folder).unwrap();
    mac.core
        .set_project_folder(&project, Some(folder.to_string_lossy().into()))
        .await
        .unwrap();
    const TYPO: &str = "One more thing: that line must have TYPO-OK in it too.";
    const FIXED: &str = "One more thing: that line must have FIXED-OK in it too.";
    let chat = at_a_command(&mac, &project, ChatAgent::ClaudeCode).await;
    mac.core.send_message(&chat, TYPO).await.unwrap();
    // The CLI has it by then, and reads it when the command ends.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let queue = mac.core.store().read(|c| turns::queue(c, id(&chat)));
    let message = queue.unwrap()[0].id.to_string();
    let hold = TurnAction::HoldQueued {
        id: message.clone(),
    };
    mac.core.turn_action(&chat, hold).await.unwrap();
    let save = TurnAction::SaveQueued {
        id: message,
        text: FIXED.into(),
    };
    mac.core.turn_action(&chat, save).await.unwrap();
    until("the turn ended", TURN * 2, || {
        status(&mac, &chat) == Some(ChatStatus::Idle) && queued(&mac, &chat) == 0
    })
    .await;
    let answer = last_answer(&mac, &chat);
    println!("ClaudeCode answered the edited message: {answer}");
    assert_eq!(arrived(&mac, &chat, FIXED), (1, 1));
    assert_eq!(arrived(&mac, &chat, TYPO), (0, 0));
    assert!(answer.contains("FIXED-OK"), "{answer}");
    assert!(!answer.contains("TYPO-OK"), "{answer}");
    mac.core.shutdown().await;
}

//! The live check of #162: a Claude Code chat and a Codex chat, with the
//! real CLIs on the cheapest models, move from a "Mac" core to a "server"
//! core and continue from the catch-up. The target starts a fresh native
//! session, so a code word given before the Move can only reach the
//! answer after it through the catch-up note.
//!
//! Spends a little usage, so it's ignored by default. It runs the
//! recording profile's CLI homes (docs/TESTING.md, "Re-recording agent
//! fixtures"):
//!
//! ```sh
//! cargo test -p aitvaras-viewmodels --test live_move -- --ignored --nocapture
//! ```
#![allow(clippy::unwrap_used, clippy::print_stdout)]

mod live_common;

use std::time::Duration;

use aitvaras_mesh::MemoryNetwork;
use aitvaras_viewmodels::{ChatAgent, ChatMode, MoveOptions, MoveStarted, ProjectStorage};
use live_common::{idle, last_answer, peer, status, until};

async fn moves_and_continues(agent: ChatAgent) {
    let net = MemoryNetwork::new();
    let server = peer(&net, "Server").await;
    let mac = peer(&net, "Mac").await;
    let link = server.mesh.open_pairing().encode();
    mac.core.pair(&link).await.unwrap();
    for (used, user) in [(&server.core, &mac.core), (&mac.core, &server.core)] {
        let id = user.device_id().unwrap();
        used.set_device_access(&id, true, None).await.unwrap();
    }
    let project = mac.core.create_project("Live").await.unwrap().id;
    let p: aitvaras_model::ProjectId = project.parse().unwrap();
    until("the project syncs", Duration::from_secs(10), || {
        server
            .core
            .store()
            .read(|conn| aitvaras_store::ops::get_project(conn, p))
            .unwrap()
            .is_some()
    })
    .await;
    mac.core
        .set_project_storage(&project, ProjectStorage::LinkedFolder)
        .await
        .unwrap();
    for peer in [&mac, &server] {
        let folder = peer.dir.path().join("live");
        std::fs::create_dir_all(&folder).unwrap();
        peer.core
            .set_project_folder(&project, Some(folder.to_string_lossy().into()))
            .await
            .unwrap();
    }

    let chat = mac
        .core
        .start_chat_in_mode(
            &project,
            agent,
            "Remember this code word for later: kumquat. Reply with just OK.",
            ChatMode::Ask,
        )
        .await
        .unwrap();
    idle(&mac, &chat).await;
    println!("Mac answered: {}", last_answer(&mac, &chat));

    let started = mac
        .core
        .move_chat(
            &chat,
            &server.core.device_id().unwrap(),
            MoveOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(started, MoveStarted::Moved);
    until("the server owns it", Duration::from_secs(30), || {
        status(&server, &chat).is_some()
    })
    .await;
    assert!(status(&mac, &chat).is_none(), "exactly one owner");

    server
        .core
        .send_message(
            &chat,
            "What was the code word I gave you earlier, and which device do you run on now? \
             Reply in one line.",
        )
        .await
        .unwrap();
    idle(&server, &chat).await;
    let answer = last_answer(&server, &chat);
    println!("Server answered: {answer}");
    let lower = answer.to_lowercase();
    assert!(
        lower.contains("kumquat"),
        "the catch-up carried the chat: {answer}"
    );
    assert!(
        lower.contains("server"),
        "the fact line names the device: {answer}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: runs Claude Code on the cheapest model"]
async fn a_claude_code_chat_moves_and_continues_from_the_catch_up() {
    moves_and_continues(ChatAgent::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: runs Codex on the cheapest model"]
async fn a_codex_chat_moves_and_continues_from_the_catch_up() {
    moves_and_continues(ChatAgent::Codex).await;
}

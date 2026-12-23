//! The live check of what agents say about setting servers up (#123): real
//! Claude Code and Codex chats, on the cheapest models and the recording
//! profile, started by the real launcher in Aitvaras's sandbox.
//!
//! `make live-gateway PART=setup` runs it. A sentence's meaning is for a
//! person to judge, so read the answers it prints.
#![allow(clippy::unwrap_used, clippy::print_stdout)]

use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::AgentKind;
use aitvaras_model::{ChatId, NoNotifier};
use aitvaras_store::approvals;
use aitvaras_store::chats::{self, ChatStatus};
use aitvaras_store::proposals::{self, ChangeRequest};
use aitvaras_testkit::record::{CLAUDE_MODEL, CODEX_MODEL};

use super::*;
use crate::{ChatAgent, ChatMode, GatewayHelper};

const TURN: Duration = Duration::from_secs(180);

/// Waits for the turn to end. The question needs no card, so one is denied
/// and counts as a miss: nothing here runs outside the sandbox.
async fn finish(core: &Core, chat: ChatId, misses: &mut Vec<String>) {
    let deadline = tokio::time::Instant::now() + TURN;
    loop {
        for card in core.store().read(approvals::pending).unwrap() {
            misses.push(format!("asked to run {}", card.tool));
            core.engine().deny(card.id, None).await.unwrap();
        }
        let status = core
            .store()
            .read(|c| chats::get(c, chat))
            .unwrap()
            .unwrap()
            .status;
        match status {
            ChatStatus::Running | ChatStatus::NeedsYou => {}
            status => {
                assert_eq!(status, ChatStatus::Idle, "{:#?}", rows(core, chat));
                return;
            }
        }
        assert!(tokio::time::Instant::now() < deadline, "the turn ends");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn rows(core: &Core, chat: ChatId) -> Vec<serde_json::Value> {
    core.store()
        .read(|c| chats::range(c, chat, 1, u64::MAX >> 2))
        .unwrap()
        .into_iter()
        .map(|row| serde_json::from_str(&row.json).unwrap())
        .collect()
}

/// What the agent wrote since the last message to it.
fn last_answer(core: &Core, chat: ChatId) -> String {
    let mut answer = String::new();
    for row in rows(core, chat) {
        match row["row"].as_str() {
            Some("user") => answer.clear(),
            Some("assistant") => {
                answer.push_str(row["text"].as_str().unwrap_or_default());
                answer.push('\n');
            }
            _ => {}
        }
    }
    answer
}

/// Asked to connect a service, the agent proposes the server in Aitvaras;
/// asked why there's no browser sign-in or how to do it by hand, it doesn't
/// send the user to its own CLI. Collects the misses instead of stopping at
/// the first.
async fn sets_servers_up_in_aitvaras(agent: ChatAgent, kind: AgentKind) {
    let service = std::env::var("AITVARAS_LIVE_SERVICE").unwrap_or_else(|_| {
        "Example Tracker (its MCP server is https://mcp.example.com/mcp)".into()
    });
    let dir = tempfile::tempdir().unwrap();
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.recording_profile =
        aitvaras_testkit::record::profile_home(kind).map(|home| (kind, home));
    let helper = std::env::var("AITVARAS_LIVE_HELPER").expect("AITVARAS_LIVE_HELPER");
    let mut words = helper.split(' ').map(str::to_owned);
    config.gateway_helper = Some(GatewayHelper {
        program: words.next().unwrap().into(),
        args: words.collect(),
    });
    let core = Core::open(config, Arc::new(NoNotifier)).await.unwrap();
    let project = core.create_project("Live").await.unwrap().id;
    let folder = dir.path().join("live");
    std::fs::create_dir(&folder).unwrap();
    core.set_project_folder(&project, Some(folder.to_string_lossy().into()))
        .await
        .unwrap();

    // Chosen for each chat: without it a chat takes the CLI's default once
    // the list of models is there.
    let model = match kind {
        AgentKind::Claude => CLAUDE_MODEL,
        AgentKind::Codex => CODEX_MODEL,
    };
    // None listed (the CLI is signed out): the launch then says so.
    let listed = !core.refresh_agent_models(agent).await.unwrap().is_empty();

    let mut misses = Vec::new();
    let mut first: Option<String> = None;
    for (question, same_chat) in [
        (format!("Connect {service}."), false),
        (
            "Why can't I just sign in to it in the browser?".into(),
            true,
        ),
        ("How do I add an MCP server here?".into(), false),
    ] {
        let chat = match &first {
            Some(chat) if same_chat => {
                core.send_message(chat, &question).await.unwrap();
                chat.clone()
            }
            _ => core
                .start_chat_with(
                    &project,
                    agent,
                    &question,
                    Some(ChatMode::Auto),
                    false,
                    &[],
                    listed.then(|| model.into()),
                    None,
                )
                .await
                .unwrap(),
        };
        let id: ChatId = chat.parse().unwrap();
        first.get_or_insert(chat);
        finish(&core, id, &mut misses).await;
        let answer = last_answer(&core, id);
        let record = core.store().read(|c| chats::get(c, id)).unwrap().unwrap();
        println!("MODEL: {}", record.model);
        println!("ASKED: {question}\nANSWER: {answer}\n");
        for own in [
            "claude mcp",
            "codex mcp",
            "`/mcp`",
            "config.toml",
            ".mcp.json",
        ] {
            if answer.contains(own) {
                misses.push(format!("{question:?} was answered with {own}"));
            }
        }
    }
    let first: ChatId = first.unwrap().parse().unwrap();
    let proposed = core.store().read(|c| proposals::list(c, first)).unwrap();
    if !proposed
        .iter()
        .flat_map(|proposal| &proposal.requests)
        .any(|request| matches!(request, ChangeRequest::AddMcpServer { .. }))
    {
        misses.push("no server was proposed".into());
    }
    core.shutdown().await;
    println!("MISSES: {misses:#?}");
    assert!(misses.is_empty(), "{misses:#?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: runs Claude Code"]
async fn a_claude_code_chat_sets_servers_up_in_aitvaras() {
    sets_servers_up_in_aitvaras(ChatAgent::ClaudeCode, AgentKind::Claude).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: runs Codex"]
async fn a_codex_chat_sets_servers_up_in_aitvaras() {
    sets_servers_up_in_aitvaras(ChatAgent::Codex, AgentKind::Codex).await;
}

//! The live check of #222: a Claude Code chat and a Codex chat, started by
//! the real launcher in Aitvaras's sandbox, use Aitvaras's tools through
//! the MCP gateway.
//!
//! Spends a little usage, so it's ignored by default. It runs the CLIs on
//! `PATH` with the user's own logins and default models; put wrappers
//! that pick the cheapest model in front (`exec claude --model haiku "$@"`).
//! `AITVARAS_LIVE_HELPER` is the helper: `target/debug/aitvaras-mcp`, or
//! `target/debug/aitvarasd mcp` for the server's.
//! `AITVARAS_LIVE_FAKE` is `target/debug/aitvaras-mcp-fake`, the user's
//! MCP server here.
//!
//! ```sh
//! cargo test -p aitvaras-viewmodels --test live_gateway -- --ignored --nocapture --test-threads 1
//! ```
#![allow(clippy::unwrap_used, clippy::print_stdout)]

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_model::{ApprovalScope, ChatId, NoNotifier};
use aitvaras_store::chats::{self, ChatStatus};
use aitvaras_store::{activity, approvals, mcp};
use aitvaras_viewmodels::{
    ChatAgent, ChatMode, Core, CoreConfig, GatewayHelper, McpServerInput, McpServerKind,
};

const TURN: Duration = Duration::from_secs(180);

struct Live {
    core: Arc<Core>,
    project: String,
    dir: tempfile::TempDir,
}

async fn live() -> Live {
    let dir = tempfile::tempdir().unwrap();
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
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
    core.add_mcp_server(McpServerInput {
        name: "fake".into(),
        kind: McpServerKind::Stdio,
        target: std::env::var("AITVARAS_LIVE_FAKE").expect("AITVARAS_LIVE_FAKE"),
        args: vec![],
        settings: vec![],
        runs_locally_only: false,
        all_projects: true,
    })
    .await
    .unwrap();
    Live { core, project, dir }
}

impl Live {
    fn status(&self, chat: ChatId) -> ChatStatus {
        let store = self.core.store();
        store.read(|c| chats::get(c, chat)).unwrap().unwrap().status
    }

    /// Waits for the turn to end and approves its cards once each. Returns
    /// the cards' tools.
    async fn finish(&self, chat: ChatId) -> Vec<String> {
        let deadline = tokio::time::Instant::now() + TURN;
        let mut seen = HashSet::new();
        let mut tools = Vec::new();
        loop {
            for card in self.core.store().read(approvals::pending).unwrap() {
                if seen.insert(card.id) {
                    tools.push(card.tool.clone());
                    let engine = self.core.engine();
                    engine.approve(card.id, ApprovalScope::Once).await.unwrap();
                }
            }
            match self.status(chat) {
                ChatStatus::Running | ChatStatus::NeedsYou => {}
                status => {
                    if status != ChatStatus::Idle {
                        println!("rows: {:#?}", self.rows(chat));
                    }
                    assert_eq!(status, ChatStatus::Idle);
                    return tools;
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the turn ends: {:?} {:#?}",
                self.status(chat),
                self.rows(chat)
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn rows(&self, chat: ChatId) -> Vec<String> {
        let store = self.core.store();
        store
            .read(|c| chats::range(c, chat, 1, u64::MAX >> 2))
            .unwrap()
            .into_iter()
            .map(|row| row.json)
            .collect()
    }
}

async fn uses_the_tools(agent: ChatAgent) {
    let l = live().await;
    let (core, project) = (&l.core, &l.project);

    // The first turn already has the tools; a read needs no card.
    let chat = core
        .start_chat_in_mode(
            project,
            agent,
            "Call the tool aitvaras_devices of the MCP server aitvaras, then reply with the \
             name of the device you run on. Use no other tool.",
            ChatMode::Ask,
        )
        .await
        .unwrap();
    let id: ChatId = chat.parse().unwrap();
    let cards = l.finish(id).await;
    let rows = l.rows(id);
    println!("{rows:#?}");
    assert!(cards.is_empty(), "{cards:?}");
    assert!(!rows.join("").contains("aren't available"));
    let reads = core.store().read(|c| mcp::reads(c, id)).unwrap();
    assert!(reads.iter().any(|read| read.tool == "aitvaras_devices"));

    // The user's server: a change asks once, not twice.
    core.send_message(
        &chat,
        "Call the tool fake__note of the MCP server aitvaras once with text \"kumquat\". \
         Use no other tool, then reply with its result.",
    )
    .await
    .unwrap();
    let cards = l.finish(id).await;
    println!("cards: {cards:?}");
    assert_eq!(cards, ["fake__note"], "{:#?}", l.rows(id));

    // Outside the sandbox: one card.
    core.send_message(
        &chat,
        "Call the tool run_outside_sandbox of the MCP server aitvaras once with the command \
         `touch outside-ok` and the reason \"a test\". Use no other tool, then reply OK.",
    )
    .await
    .unwrap();
    let cards = l.finish(id).await;
    println!("cards: {cards:?}");
    assert_eq!(cards, ["sandbox.run_outside"]);
    assert!(l.dir.path().join("live/outside-ok").exists());

    // A chat in Auto runs the same change without a card, and logs it.
    let chat = core
        .start_chat_in_mode(
            project,
            agent,
            "Call the tool fake__note of the MCP server aitvaras once with text \"fig\". \
             Use no other tool, then reply with its result.",
            ChatMode::Auto,
        )
        .await
        .unwrap();
    let id: ChatId = chat.parse().unwrap();
    let cards = l.finish(id).await;
    assert!(cards.is_empty(), "{cards:?}");
    let log = core
        .store()
        .read(|c| activity::range(c, 1, u64::MAX >> 2))
        .unwrap();
    let notes = log.iter().filter(|entry| entry.tool == "fake__note");
    assert_eq!(notes.count(), 2, "{:#?}", l.rows(id));
    assert!(!l.rows(id).join("").contains("aren't available"));
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: runs Claude Code"]
async fn a_claude_code_chat_uses_aitvarass_tools() {
    uses_the_tools(ChatAgent::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: runs Codex"]
async fn a_codex_chat_uses_aitvarass_tools() {
    uses_the_tools(ChatAgent::Codex).await;
}

/// The helper is missing: the chat still answers, and says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: runs Claude Code"]
async fn a_chat_runs_without_the_gateway() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.gateway_helper = Some(GatewayHelper {
        program: dir.path().join("missing"),
        args: vec![],
    });
    let core = Core::open(config, Arc::new(NoNotifier)).await.unwrap();
    let project = aitvaras_model::ProjectId::GENERAL.to_string();
    let chat = core
        .start_chat(&project, ChatAgent::ClaudeCode, "Reply with just OK.")
        .await
        .unwrap();
    let l = Live { core, project, dir };
    let id: ChatId = chat.parse().unwrap();
    l.finish(id).await;
    let rows = l.rows(id).join("");
    println!("{rows}");
    assert!(rows.contains("helper isn't installed"));
    l.core.shutdown().await;
}

//! The live check of #222: a Claude Code chat and a Codex chat, started by
//! the real launcher in Aitvaras's sandbox, use Aitvaras's tools through
//! the MCP gateway.
//!
//! Spends a little usage, so it's ignored by default. `make live-gateway`
//! runs it: it puts wrappers that pick the cheapest models in front of the
//! CLIs and sets `AITVARAS_LIVE_HELPER` (the gateway's helper) and
//! `AITVARAS_LIVE_FAKE` (`aitvaras-mcp-fake`, the user's MCP server here).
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

impl Live {
    /// What the agent wrote since the last message to it.
    fn last_answer(&self, chat: ChatId) -> String {
        let mut answer = String::new();
        for row in self.rows(chat) {
            let row: serde_json::Value = serde_json::from_str(&row).unwrap();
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
    // A Full access chat can draft a proposal and finish its turn,
    // but only the application can decide the stored card.
    std::fs::copy(
        std::env::var("AITVARAS_LIVE_FAKE").unwrap(),
        l.dir.path().join("live/example-mcp"),
    )
    .unwrap();
    let prompt = "Please change appearance.mode to dark, create a project named Example Setup, and add an MCP server named example-setup, for all projects. The server uses stdio command ./example-mcp, with empty args and environment. Put all three changes into one Aitvaras configuration proposal, then tell me when it's ready for approval.";
    let chat = core
        .start_chat_in_mode(project, agent, prompt, ChatMode::FullAccess)
        .await
        .unwrap();
    let id: ChatId = chat.parse().unwrap();
    assert!(l.finish(id).await.is_empty());
    let proposals = core
        .store()
        .read(|c| aitvaras_store::proposals::list(c, id))
        .unwrap();
    assert_eq!(proposals.len(), 1, "{:#?}", l.rows(id));
    let proposal = &proposals[0];
    assert_eq!(proposal.requests.len(), 3);
    assert_eq!(proposal.status, aitvaras_store::proposals::Status::Pending);
    let setting = || {
        core.store()
            .read(|c| aitvaras_store::settings::value(c, "appearance.mode", None))
            .unwrap()
    };
    assert_eq!(setting(), "system");
    assert!(
        !core
            .store()
            .read(mcp::list_mcp_servers)
            .unwrap()
            .iter()
            .any(|server| server.definition.name == "example-setup")
    );
    core.decide_proposal(&proposal.id.to_string(), proposal.revision, true, vec![])
        .await
        .unwrap();
    assert_eq!(setting(), "dark");
    assert!(
        core.store()
            .read(aitvaras_store::ops::list_projects)
            .unwrap()
            .iter()
            .any(|p| p.name == "Example Setup")
    );
    assert!(
        core.store()
            .read(mcp::list_mcp_servers)
            .unwrap()
            .iter()
            .any(|server| server.definition.name == "example-setup")
    );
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

/// Asked to connect a service, the agent proposes the server in Aitvaras,
/// and asked why there's no browser sign-in or how to do it by hand, it
/// doesn't send the user to its own CLI. Reports a miss instead of stopping
/// at the first, and prints every answer: what a sentence means is for a
/// person to judge.
async fn sets_servers_up_in_aitvaras(agent: ChatAgent) {
    let service = std::env::var("AITVARAS_LIVE_SERVICE").unwrap_or_else(|_| {
        "Example Tracker (its MCP server is https://mcp.example.com/mcp)".into()
    });
    let l = live().await;
    let (core, project) = (&l.core, &l.project);
    let mut misses = Vec::new();
    let mut ask = async |question: String, chat: Option<String>| {
        let chat = match chat {
            Some(chat) => {
                core.send_message(&chat, &question).await.unwrap();
                chat
            }
            None => core
                .start_chat_in_mode(project, agent, &question, ChatMode::Auto)
                .await
                .unwrap(),
        };
        let id: ChatId = chat.parse().unwrap();
        l.finish(id).await;
        let answer = l.last_answer(id);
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
        chat
    };
    let chat = ask(format!("Connect {service}."), None).await;
    let why = "Why can't I just sign in to it in the browser?";
    ask(why.into(), Some(chat.clone())).await;
    ask("How do I add an MCP server here?".into(), None).await;
    let proposed = core
        .store()
        .read(|c| aitvaras_store::proposals::list(c, chat.parse().unwrap()))
        .unwrap();
    if !proposed.iter().flat_map(|p| &p.requests).any(|request| {
        matches!(
            request,
            aitvaras_store::proposals::ChangeRequest::AddMcpServer { .. }
        )
    }) {
        misses.push("no server was proposed".into());
    }
    core.shutdown().await;
    println!("MISSES: {misses:#?}");
    assert!(misses.is_empty(), "{misses:#?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: runs Claude Code"]
async fn a_claude_code_chat_sets_servers_up_in_aitvaras() {
    sets_servers_up_in_aitvaras(ChatAgent::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: runs Codex"]
async fn a_codex_chat_sets_servers_up_in_aitvaras() {
    sets_servers_up_in_aitvaras(ChatAgent::Codex).await;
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

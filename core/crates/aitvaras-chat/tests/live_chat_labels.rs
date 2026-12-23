//! Live title check through the chat service and the installed CLI launch path.
//! Put aitvaras-mcp and the official CLIs on PATH. The cheapest models run
//! in the same signed-in profiles as the live Move checks.

#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::{AgentKind, launch::Profile};
use aitvaras_chat::{ChatGateway, ChatService, CliLauncher, Helper};
use aitvaras_model::{Mode, NoNotifier, ProjectId, RandomIds};
use aitvaras_policy::{Engine, ToolRegistry};
use aitvaras_store::{Store, StoreConfig, activity, approvals, chats};
use aitvaras_testkit::ManualClock;
use aitvaras_testkit::record::{CLAUDE_MODEL, CODEX_MODEL, profile_home};
use aitvaras_tools::{Gateway, MemorySecrets};

/// `offered`: the agent has the tool that names its chat. Without it Aitvaras
/// asks once the turn has ended.
async fn live_title(kind: AgentKind, model: &str, offered: bool) {
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile {
        name: "recording".into(),
        home: Some(profile_home(kind).expect("recording profile")),
        env: Vec::new(),
        mcp: Default::default(),
    };
    let store = Store::open(StoreConfig {
        path: dir.path().join("core.sqlite"),
        clock: ManualClock::new(),
        ids: Arc::new(RandomIds),
        readers: 2,
    })
    .unwrap();
    let engine = Engine::new(store.clone(), ToolRegistry::new(), Arc::new(NoNotifier));
    let helper = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .map(|dir| dir.join("aitvaras-mcp"))
        .find(|path| path.is_absolute() && path.is_file())
        .expect("install the aitvaras-mcp helper on PATH");
    let sockets = tempfile::tempdir_in("/tmp").unwrap();
    let gateway = Arc::new(Gateway::new(
        store.clone(),
        engine.clone(),
        Arc::new(MemorySecrets::new()),
    ));
    let gateway = Arc::new(ChatGateway::new(
        gateway,
        sockets.path().join("gw"),
        Helper {
            program: helper,
            args: Vec::new(),
        },
    ));
    let launcher = CliLauncher::from_environment()
        .with_denied(vec![dir.path().to_path_buf()])
        .with_profile(profile, model);
    let launcher = if offered {
        launcher.with_gateway(gateway)
    } else {
        launcher
    };
    let service = ChatService::new(
        store.clone(),
        engine,
        Arc::new(launcher),
        dir.path().join("workspace"),
        Arc::new(RandomIds),
    );
    service.recover().await.unwrap();
    let mut changes = store.subscribe();
    let id = service
        .start_chat_in_mode(
            ProjectId::GENERAL,
            kind,
            "Explain how to prune basil in one sentence.",
            Some(Mode::Ask),
        )
        .await
        .unwrap();
    let chat = tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            let chat = store.read(|conn| chats::get(conn, id)).unwrap().unwrap();
            let cards = store.read(approvals::pending).unwrap();
            assert!(
                cards.is_empty(),
                "Unexpected approvals: {:?}",
                cards.iter().map(|card| &card.tool).collect::<Vec<_>>()
            );
            if !chat.status.is_active() && (offered || !chat.title_pending) {
                break chat;
            }
            changes.recv().await.unwrap();
        }
    })
    .await
    .expect("the first real turn should finish");
    service.shutdown().await;
    if chat.status != chats::ChatStatus::Idle {
        let markers = store
            .read(|conn| chats::range(conn, id, 1, chat.rows))
            .unwrap()
            .into_iter()
            .filter_map(|row| {
                match serde_json::from_str::<aitvaras_agents::transcript::Row>(&row.json) {
                    Ok(aitvaras_agents::transcript::Row::Marker(marker)) => Some(marker),
                    _ => None,
                }
            })
            .collect::<Vec<_>>();
        panic!("Live turn ended with {:?}: {markers:?}", chat.status);
    }
    let entries = store
        .read(|conn| activity::range(conn, 1, u64::MAX >> 2))
        .unwrap();
    assert!(entries.iter().any(|entry| {
        entry.tool
            == if offered {
                aitvaras_agents::launch::SET_CHAT_TITLE_TOOL
            } else {
                "chat.name"
            }
            && entry.provenance.chat == Some(id)
            && matches!(entry.outcome, aitvaras_model::Outcome::Succeeded { .. })
    }));
    assert_ne!(chat.title, "Explain how to prune basil in");
    let words = 2..=if offered { 4 } else { 5 };
    assert!(words.contains(&chat.title.split_whitespace().count()));
    println!("{}: {}", chat.title, chat.glyph);
    assert!(!["chat", "folder"].contains(&chat.glyph.as_str()));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Claude Code profile"]
async fn claude_titles_its_own_chat() {
    live_title(AgentKind::Claude, CLAUDE_MODEL, true).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Claude Code profile"]
async fn a_claude_chat_its_agent_didnt_name_gets_a_name() {
    live_title(AgentKind::Claude, CLAUDE_MODEL, false).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Codex profile"]
async fn codex_titles_its_own_chat() {
    live_title(AgentKind::Codex, CODEX_MODEL, true).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Codex profile"]
async fn a_codex_chat_its_agent_didnt_name_gets_a_name() {
    live_title(AgentKind::Codex, CODEX_MODEL, false).await;
}

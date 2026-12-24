//! Live check of web research in Auto through the real CLIs: the agent
//! searches, opens a page with its own tool and with `curl`, and the test
//! prints every row, card and activity entry.
//!
//! `cargo test -p aitvaras-chat --test live_web -- --ignored --nocapture`

#![allow(clippy::unwrap_used)]
// The report of what happened is the point of this test.
#![allow(clippy::print_stdout)]

use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::{AgentKind, launch::Profile};
use aitvaras_chat::{ChatService, CliLauncher};
use aitvaras_model::{Mode, NoNotifier, ProjectId, RandomIds};
use aitvaras_policy::{Engine, ToolRegistry};
use aitvaras_store::{Store, StoreConfig, activity, approvals, chats};
use aitvaras_testkit::ManualClock;
use aitvaras_testkit::record::{CLAUDE_MODEL, CODEX_MODEL, profile_home};

/// Runs `asked` in Auto, denies every card, and returns the cards' summaries.
async fn research(kind: AgentKind, model: &str, asked: &str) -> Vec<String> {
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
    let launcher = CliLauncher::from_environment()
        .with_denied(vec![dir.path().to_path_buf()])
        .with_profile(profile, model);
    let service = ChatService::new(
        store.clone(),
        engine.clone(),
        Arc::new(launcher),
        dir.path().join("workspace"),
        Arc::new(RandomIds),
    );
    service.recover().await.unwrap();
    let mut changes = store.subscribe();
    let id = service
        .start_chat_in_mode(ProjectId::GENERAL, kind, asked, Some(Mode::Auto))
        .await
        .unwrap();
    let mut cards = Vec::new();
    let record = tokio::time::timeout(Duration::from_secs(240), async {
        loop {
            for card in store.read(approvals::pending).unwrap() {
                println!("{kind:?} CARD {} blocked={:?}", card.summary, card.blocked);
                cards.push(card.summary.clone());
                engine.deny(card.id, None).await.unwrap();
            }
            let chat = store.read(|conn| chats::get(conn, id)).unwrap().unwrap();
            if !chat.status.is_active() {
                break chat;
            }
            let _ = changes.recv().await;
        }
    })
    .await
    .expect("the turn should finish");
    service.shutdown().await;
    for row in store
        .read(|conn| chats::range(conn, id, 1, record.rows))
        .unwrap()
    {
        println!(
            "{kind:?} ROW {}",
            row.json.chars().take(700).collect::<String>()
        );
    }
    for entry in store
        .read(|conn| activity::range(conn, 1, u64::MAX >> 2))
        .unwrap()
    {
        println!("{kind:?} LOG {} {:?}", entry.summary, entry.outcome);
    }
    cards
}

const ASKED: &str = "I'm testing your web tools. Do each step once, in this order, without asking me and \
    without retrying: 1. Do a web search for 'Android BluetoothAdapter disable deprecated'. \
    2. Open https://developer.android.com/reference/android/bluetooth/BluetoothAdapter with your \
    web page tool. 3. Run the shell command: curl -sS -m 20 -o /dev/null -w '%{http_code}' \
    https://developer.android.com/ . Then say in one line per step whether it worked, with the exact error if not.";

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Claude Code profile"]
async fn claude_researches_without_cards() {
    let cards = research(AgentKind::Claude, CLAUDE_MODEL, ASKED).await;
    assert!(
        cards.iter().all(|card| !card.starts_with("Web")),
        "{cards:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Codex profile"]
async fn codex_researches_without_cards() {
    let cards = research(AgentKind::Codex, CODEX_MODEL, ASKED).await;
    assert!(
        cards.iter().all(|card| !card.starts_with("web")),
        "{cards:?}"
    );
}

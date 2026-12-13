//! Live check of the Model chip's core (#282): each installed CLI lists its
//! models, a chat runs with the chosen one, and a change mid-chat applies
//! at the next turn by starting the CLI again on its session. Runs the
//! cheapest models in the signed-in recording profiles.

#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::{AgentKind, launch::Profile, models::safe_value};
use aitvaras_chat::{ChatService, CliLauncher, StartOptions};
use aitvaras_model::{Mode, NoNotifier, ProjectId, RandomIds};
use aitvaras_policy::{Engine, ToolRegistry};
use aitvaras_store::{Store, StoreConfig, chats};
use aitvaras_testkit::ManualClock;
use aitvaras_testkit::record::{CLAUDE_MODEL, CODEX_MODEL, profile_home};

async fn wait_idle(store: &Store, id: aitvaras_model::ChatId) -> chats::ChatRecord {
    let mut changes = store.subscribe();
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let chat = store.read(|conn| chats::get(conn, id)).unwrap().unwrap();
            if !chat.status.is_active() {
                break chat;
            }
            changes.recv().await.unwrap();
        }
    })
    .await
    .expect("the turn should finish")
}

async fn live_models(kind: AgentKind, cheapest: &str) {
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
        .with_profile(profile, cheapest);
    let service = ChatService::new(
        store.clone(),
        engine,
        Arc::new(launcher),
        dir.path().join("workspace"),
        Arc::new(RandomIds),
    );
    service.recover().await.unwrap();

    let models = service.refresh_models(kind, true).await.unwrap();
    eprintln!(
        "{kind:?} lists: {:?}",
        models
            .iter()
            .map(|m| (&m.id, &m.efforts))
            .collect::<Vec<_>>()
    );
    assert!(!models.is_empty(), "the CLI lists its models");
    assert!(models.iter().all(|m| safe_value(&m.id)));
    assert_eq!(
        models.iter().filter(|m| m.default).count(),
        1,
        "one default"
    );

    // The cheapest model: the recordings' alias resolves to one in the list.
    let model = models
        .iter()
        .find(|m| m.id.contains(cheapest))
        .unwrap_or_else(|| panic!("{cheapest} isn't listed"));
    let efforts = &model.efforts;
    let first = efforts.first().cloned().unwrap_or_default();
    let id = service
        .start_chat_with(
            ProjectId::GENERAL,
            kind,
            "Reply with the single word: pong",
            StartOptions {
                mode: Some(Mode::Ask),
                model: Some(model.id.clone()),
                effort: Some(first.clone()),
                ..StartOptions::default()
            },
        )
        .await
        .unwrap();
    let chat = wait_idle(&store, id).await;
    assert_eq!(chat.status, chats::ChatStatus::Idle, "the first turn ran");
    assert_eq!(chat.model, model.id);

    // Another effort from the next turn on: the CLI starts again, resumed.
    let other = efforts.get(1).cloned().unwrap_or_default();
    service.set_model(id, &model.id, &other).await.unwrap();
    service
        .send(id, "Reply with the single word: ping")
        .await
        .unwrap();
    let chat = wait_idle(&store, id).await;
    assert_eq!(
        chat.status,
        chats::ChatStatus::Idle,
        "the turn after the change ran"
    );
    assert_eq!(chat.effort, other);
    let rows = store
        .read(|conn| chats::range(conn, id, 1, chat.rows))
        .unwrap();
    let answers = rows
        .iter()
        .filter(|row| row.json.contains("\"assistant\""))
        .count();
    assert!(answers >= 2, "both turns answered: {rows:?}");
    service.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Claude Code profile"]
async fn claude_lists_its_models_and_switches_effort() {
    live_models(AgentKind::Claude, CLAUDE_MODEL).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Codex profile"]
async fn codex_lists_its_models_and_switches_effort() {
    live_models(AgentKind::Codex, CODEX_MODEL).await;
}

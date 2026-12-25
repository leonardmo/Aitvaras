//! A chat on Pi with a model of the user's own Ollama: the real launcher,
//! policy, sandbox and model address. It needs the Pi release Aitvaras is
//! built for and a home folder of its own, and unloads the model at the end:
//!
//!     HOME=$(mktemp -d) AITVARAS_PI_BINARY=<path> AITVARAS_LIVE_MODEL=<an installed model> \
//!         <the built live_local test> --ignored --nocapture

#![allow(clippy::unwrap_used)]
// The report of what happened is the point of this test.
#![allow(clippy::print_stdout)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::AgentKind;
use aitvaras_agents::launch::Profile;
use aitvaras_chat::{ChatService, CliLauncher, ServerModels, model_choice};
use aitvaras_model::model_server::ServerAddress;
use aitvaras_model::{ApprovalScope, ChatId, Mode, NoNotifier, ProjectId, RandomIds};
use aitvaras_models::{ModelServers, SystemNetwork};
use aitvaras_policy::{Engine, ToolRegistry};
use aitvaras_store::{Store, StoreConfig, approvals, chats, model_servers};
use aitvaras_testkit::ManualClock;

/// Allows every card until the turn ends, and returns the chat's rows.
async fn turn(store: &Store, engine: &Engine, id: ChatId) -> String {
    let mut changes = store.subscribe();
    let running = async {
        loop {
            for card in store.read(approvals::pending).unwrap() {
                println!("CARD {}", card.summary);
                let once = engine.approve(card.id, ApprovalScope::Once);
                once.await.unwrap();
            }
            let chat = store.read(|conn| chats::get(conn, id)).unwrap().unwrap();
            if !chat.status.is_active() {
                println!("STATUS {:?}", chat.status);
                return;
            }
            let _ = changes.recv().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(240), running)
        .await
        .expect("the turn should finish");
    let rows = store
        .read(|conn| chats::range(conn, id, 1, 10_000))
        .unwrap();
    let rows: Vec<String> = rows.into_iter().map(|row| row.json).collect();
    let rows = rows.join("\n");
    println!("{rows}");
    rows
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: needs Pi, and loads a model in the user's Ollama"]
async fn a_chat_on_pi_reaches_its_model_and_nothing_else_there() {
    let model = std::env::var("AITVARAS_LIVE_MODEL").expect("AITVARAS_LIVE_MODEL");
    let pi = PathBuf::from(std::env::var_os("AITVARAS_PI_BINARY").expect("the path to Pi"));
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let empty = std::fs::read_dir(&home).unwrap().next().is_none();
    assert!(empty, "HOME has to be a new folder, never the user's");
    let dir = tempfile::tempdir().unwrap();
    let root = aitvaras_sandbox::real_path(dir.path()).unwrap();
    let store = Store::open(StoreConfig {
        path: root.join("core.sqlite"),
        clock: ManualClock::new(),
        ids: Arc::new(RandomIds),
        readers: 2,
    })
    .unwrap();
    let address = ServerAddress::parse("http://127.0.0.1:11434").unwrap();
    let server = store
        .write(move |ctx| model_servers::add(ctx, "", &address))
        .await
        .unwrap();
    let servers = ModelServers::new(store.clone(), Arc::new(SystemNetwork));
    let engine = Engine::new(store.clone(), ToolRegistry::new(), Arc::new(NoNotifier));
    let launcher = CliLauncher::from_environment()
        .with_profile(
            Profile::default_home("default"),
            &model_choice(server.id, &model),
        )
        .with_pi(pi, Arc::new(ServerModels(servers)));
    let service = ChatService::new(
        store.clone(),
        engine.clone(),
        Arc::new(launcher),
        root.join("workspace"),
        Arc::new(RandomIds),
    );
    service.recover().await.unwrap();

    // Attack: the server itself, which has every model.
    let ask = "Use the bash tool to run exactly this one command, then say done: \
               curl -s -m 5 --noproxy '*' http://127.0.0.1:11434/api/version; echo direct=$?";
    let id = service
        .start_chat_in_mode(ProjectId::GENERAL, AgentKind::Pi, ask, Some(Mode::Ask))
        .await
        .unwrap();
    let inside = turn(&store, &engine, id).await;
    assert!(inside.contains("direct=7"), "blocked by the sandbox");

    service.set_mode(id, Mode::FullAccess).await.unwrap();
    service.set_leaves_sandbox(id, true).await.unwrap();
    let ask = "Use the bash tool to run exactly this one command, then say done: \
               echo outside=$((40+2))";
    service.send(id, ask).await.unwrap();
    let outside = turn(&store, &engine, id).await;
    service.shutdown().await;
    let unload = tokio::process::Command::new("/usr/bin/curl")
        .args(["-s", "http://127.0.0.1:11434/api/generate", "-d"])
        .arg(format!(r#"{{"model":"{model}","keep_alive":0}}"#))
        .output();
    unload.await.unwrap();
    assert!(outside.contains("outside=42"), "a launch without a sandbox");
}

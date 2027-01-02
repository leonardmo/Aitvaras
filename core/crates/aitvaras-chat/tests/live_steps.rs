//! The agent's steps on the way a chat takes: the real CLI, its launcher,
//! sandbox and gateway. With Pi, whose model is scripted:
//!
//!     AITVARAS_PI_BINARY=<path> AITVARAS_LIVE_HELPER=<aitvaras-mcp> \
//!         cargo test -p aitvaras-chat --test live_steps -- --ignored pi
//!
//! And with the cheapest Claude in the recording profile, which has to be
//! signed in: the same without Pi, `--ignored claude`.

#![allow(clippy::unwrap_used)]
// What the agent did is worth reading.
#![allow(clippy::print_stdout)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::AgentKind;
use aitvaras_agents::launch::Profile;
use aitvaras_agents::transcript::{PLAN_TOOL, Row};
use aitvaras_chat::{ChatGateway, ChatService, CliLauncher, Helper, ServerModels, model_choice};
use aitvaras_model::model_server::ServerAddress;
use aitvaras_model::{Mode, NoNotifier, ProjectId, RandomIds};
use aitvaras_models::{ModelServers, SystemNetwork};
use aitvaras_policy::{Engine, ToolRegistry};
use aitvaras_store::{Store, StoreConfig, activity, approvals, chats, model_servers};
use aitvaras_testkit::record::{CLAUDE_MODEL, PI_BINARY, profile_home};
use aitvaras_testkit::{ManualClock, Reply, ScriptedModel};
use aitvaras_tools::{Gateway, MemorySecrets};
use serde_json::json;

/// The start of what an agent gets when its list falls behind.
const REMINDED: &str = "Your step list is behind your work.";

struct World {
    dir: tempfile::TempDir,
    _sockets: tempfile::TempDir,
    store: Store,
    gateway: Arc<ChatGateway>,
    engine: Arc<Engine>,
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let sockets = tempfile::tempdir_in("/tmp").unwrap();
    let store = Store::open(StoreConfig {
        path: dir.path().join("core.sqlite"),
        clock: ManualClock::new(),
        ids: Arc::new(RandomIds),
        readers: 2,
    })
    .unwrap();
    let engine = Engine::new(store.clone(), ToolRegistry::new(), Arc::new(NoNotifier));
    let gateway = Gateway::new(
        store.clone(),
        engine.clone(),
        Arc::new(MemorySecrets::new()),
    );
    let gateway = Arc::new(ChatGateway::new(
        Arc::new(gateway),
        sockets.path().join("gw"),
        Helper {
            program: std::env::var_os("AITVARAS_LIVE_HELPER")
                .expect("the path to aitvaras-mcp")
                .into(),
            args: Vec::new(),
        },
    ));
    World {
        dir,
        _sockets: sockets,
        store,
        gateway,
        engine,
    }
}

/// Runs one turn in Ask, which must not ask, and returns the last list.
async fn steps(world: World, launcher: CliLauncher, kind: AgentKind, ask: &str) -> Vec<String> {
    let store = world.store;
    let service = ChatService::new(
        store.clone(),
        world.engine,
        Arc::new(launcher.with_gateway(world.gateway)),
        world.dir.path().join("workspace"),
        Arc::new(RandomIds),
    );
    service.recover().await.unwrap();
    let mut changes = store.subscribe();
    let id = service
        .start_chat_in_mode(ProjectId::GENERAL, kind, ask, Some(Mode::Ask))
        .await
        .unwrap();
    let turn = async {
        while store
            .read(|conn| chats::get(conn, id))
            .unwrap()
            .unwrap()
            .status
            .is_active()
        {
            let cards = store.read(approvals::pending).unwrap();
            assert!(cards.is_empty(), "{cards:?}");
            let _ = changes.recv().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(180), turn)
        .await
        .expect("the turn should finish");
    let rows = store
        .read(|conn| chats::range(conn, id, 1, 10_000))
        .unwrap();
    service.shutdown().await;
    let mut lists = Vec::new();
    for row in rows {
        println!("{}", row.json);
        assert!(!row.json.contains("aitvaras_set_steps"), "a row of its own");
        assert!(!row.json.contains(REMINDED), "the reminder shows");
        if let Ok(Row::Tool { name, input, .. }) = serde_json::from_str(&row.json)
            && name == PLAN_TOOL
        {
            lists.push(input["steps"].clone());
        }
    }
    let log = store
        .read(|conn| activity::range(conn, 1, u64::MAX >> 2))
        .unwrap();
    assert!(log.iter().all(|entry| entry.tool != "aitvaras_set_steps"));
    assert_eq!(lists.len(), 1, "one list for the turn");
    lists[0]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["status"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Pi and the built aitvaras-mcp"]
async fn a_list_from_pi_reaches_the_chat() {
    let world = world();
    let list = |first: &str, second: &str| {
        Reply::call(
            "mcp__aitvaras__aitvaras_set_steps",
            json!({ "steps": [
                { "text": "Read", "status": first },
                { "text": "Write", "status": second },
            ] }),
        )
    };
    let garbage = Reply::call("mcp__aitvaras__aitvaras_set_steps", json!({ "steps": [] }));
    // Ten actions without a new list, and two more.
    let looks = (0..12).map(|_| Reply::call("read", json!({ "path": "notes.txt" })));
    let script = [list("in_progress", "pending"), garbage]
        .into_iter()
        .chain(looks)
        .chain([list("done", "in_progress")]);
    let model = ScriptedModel::start(script).await;
    let address = ServerAddress::parse(&format!("http://127.0.0.1:{}", model.port)).unwrap();
    let server = world
        .store
        .write(move |ctx| model_servers::add(ctx, "", &address))
        .await
        .unwrap();
    let servers = ModelServers::new(world.store.clone(), Arc::new(SystemNetwork));
    let launcher = CliLauncher::from_environment()
        .with_profile(
            Profile::default_home("default"),
            &model_choice(server.id, "scripted:1b"),
        )
        .with_pi(
            PathBuf::from(std::env::var_os(PI_BINARY).expect("the path to Pi")),
            Arc::new(ServerModels(servers)),
        );
    let steps = steps(world, launcher, AgentKind::Pi, "Fix it.").await;
    assert_eq!(steps, ["completed", "in_progress"]);
    assert!(model.rest().is_empty());
    // The model has it once, from the answer to the tenth action on.
    let reminders: Vec<usize> = model
        .asked()
        .iter()
        .map(|asked| asked.to_string().matches(REMINDED).count())
        .collect();
    assert_eq!(reminders.len(), 16, "no request of its own");
    assert_eq!(reminders[..12], [0; 12]);
    assert_eq!(reminders[12..], [1; 4]);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Claude Code profile"]
async fn claude_lists_its_steps() {
    let world = world();
    let profile = Profile {
        name: "recording".into(),
        home: Some(profile_home(AgentKind::Claude).expect("recording profile")),
        env: Vec::new(),
        mcp: Default::default(),
    };
    let launcher = CliLauncher::from_environment()
        .with_denied(vec![world.dir.path().to_path_buf()])
        .with_profile(profile, CLAUDE_MODEL);
    let ask = "Look at this folder with your file tools, one after the other: 1. list every \
               file, 2. search them for the word basil, 3. search for the word thyme, 4. read \
               the first file there is. Then tell me in one sentence what is there. Run no \
               shell command and change nothing.";
    let steps = steps(world, launcher, AgentKind::Claude, ask).await;
    assert!(steps.len() >= 3, "{steps:?}");
    assert!(
        steps.iter().all(|status| status == "completed"),
        "{steps:?}"
    );
}

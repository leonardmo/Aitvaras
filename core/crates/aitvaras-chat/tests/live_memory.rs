//! Live check of memory (D20): one chat saves what the user says, another
//! one uses it. Set up like `live_chat_labels.rs`.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::transcript::Row;
use aitvaras_agents::{AgentKind, launch::Profile};
use aitvaras_chat::{ChatGateway, ChatService, CliLauncher, Helper};
use aitvaras_model::{ChatId, Mode, NoNotifier, ProjectId, RandomIds};
use aitvaras_policy::{Engine, ToolRegistry};
use aitvaras_store::{Store, StoreConfig, approvals, chats, memory};
use aitvaras_testkit::ManualClock;
use aitvaras_testkit::record::{CLAUDE_MODEL, CODEX_MODEL, profile_home};
use aitvaras_tools::memory::MemoryTool;
use aitvaras_tools::{Gateway, MemorySecrets};

async fn turn(service: &Arc<ChatService>, store: &Store, kind: AgentKind, text: &str) -> ChatId {
    let id = service
        .start_chat_in_mode(ProjectId::GENERAL, kind, text, Some(Mode::Auto))
        .await
        .unwrap();
    finish(store, id).await;
    id
}

async fn finish(store: &Store, id: ChatId) {
    let mut changes = store.subscribe();
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let cards = store.read(approvals::pending).unwrap();
            assert!(cards.is_empty(), "memory asks nothing in Auto");
            let chat = store.read(|conn| chats::get(conn, id)).unwrap().unwrap();
            if !chat.status.is_active() {
                let markers: Vec<Row> = rows(store, id)
                    .into_iter()
                    .filter(|row| matches!(row, Row::Marker(_)))
                    .collect();
                assert_eq!(chat.status, chats::ChatStatus::Idle, "{markers:?}");
                break;
            }
            let _ = changes.recv().await;
        }
    })
    .await
    .expect("the turn should finish");
}

fn rows(store: &Store, id: ChatId) -> Vec<Row> {
    store
        .read(|conn| {
            let chat = chats::get(conn, id)?.unwrap();
            chats::range(conn, id, 1, chat.rows)
        })
        .unwrap()
        .iter()
        .filter_map(|row| serde_json::from_str(&row.json).ok())
        .collect()
}

struct Live {
    service: Arc<ChatService>,
    store: Store,
    _sockets: tempfile::TempDir,
}

/// A core in `dir`, as after the app starts.
async fn open(dir: &Path, kind: AgentKind, model: &str) -> Live {
    let profile = Profile {
        name: "recording".into(),
        home: Some(profile_home(kind).expect("recording profile")),
        env: Vec::new(),
        mcp: Default::default(),
    };
    let store = Store::open(StoreConfig {
        path: dir.join("core.sqlite"),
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
    for tool in MemoryTool::all(&store, None) {
        gateway.add_tool(Arc::new(tool));
    }
    let gateway = Arc::new(ChatGateway::new(
        gateway,
        sockets.path().join("gw"),
        Helper {
            program: helper,
            args: Vec::new(),
        },
    ));
    let launcher = CliLauncher::from_environment()
        .with_denied(vec![dir.to_path_buf()])
        .with_profile(profile, model)
        .with_gateway(gateway)
        .with_memory(store.clone());
    let service = ChatService::new(
        store.clone(),
        engine,
        Arc::new(launcher),
        dir.join("workspace"),
        Arc::new(RandomIds),
    );
    service.recover().await.unwrap();
    Live {
        service,
        store,
        _sockets: sockets,
    }
}

async fn live_memory(kind: AgentKind, model: &str) {
    let dir = tempfile::tempdir().unwrap();
    let Live {
        service,
        store,
        _sockets,
    } = open(dir.path(), kind, model).await;
    let saved = turn(
        &service,
        &store,
        kind,
        "Please remember for all my projects: my build robot is called Quibblewick.",
    )
    .await;
    let memories = store.read(memory::all).unwrap();
    let hit = memories
        .iter()
        .find(|m| m.text.contains("Quibblewick"))
        .unwrap_or_else(|| panic!("nothing saved: {memories:?}"));
    let kept: Vec<Row> = rows(&store, saved)
        .into_iter()
        .filter(|row| matches!(row, Row::Tool { name, .. } if name.contains("aitvaras_memory_")))
        .collect();
    let saved_id = hit.id.to_string();
    assert!(
        kept.iter().any(|row| match row {
            Row::Tool { output, .. } => serde_json::from_str::<serde_json::Value>(output)
                .is_ok_and(|value| value["memories"][0].as_str() == Some(saved_id.as_str())),
            _ => false,
        }),
        "the transcript does not link to the saved memory: {kept:?}"
    );
    assert!(
        !serde_json::to_string(&kept)
            .unwrap()
            .contains("Quibblewick"),
        "a memory row kept the text: {kept:?}"
    );

    let used = turn(
        &service,
        &store,
        kind,
        "Look in my saved memories: what is my build robot called?",
    )
    .await;
    let answer = serde_json::to_string(&rows(&store, used)).unwrap();
    service.shutdown().await;
    assert!(answer.contains("Quibblewick"), "{answer}");
}

/// A chat that goes on after the app restarts has the list of now.
async fn live_resume(kind: AgentKind, model: &str) {
    let dir = tempfile::tempdir().unwrap();
    let known = |name: &str| memory::NewMemory {
        title: "Build robot".into(),
        text: format!("The user's build robot is called {name}."),
        scope: ProjectId::GENERAL,
        always_known: true,
        sensitive: false,
        end_ms: None,
    };
    let live = open(dir.path(), kind, model).await;
    let new = known("Quibblewick");
    let old = live
        .store
        .write(move |ctx| memory::save(ctx, &new, &memory::By::user()))
        .await
        .unwrap();
    let chat = turn(&live.service, &live.store, kind, "Reply with: hello").await;
    let native = live
        .store
        .read(|conn| chats::get(conn, chat))
        .unwrap()
        .unwrap()
        .session
        .unwrap();
    live.service.shutdown().await;
    let new = known("Zanderpaw");
    live.store
        .write(move |ctx| {
            memory::erase(ctx, old)?;
            memory::save(ctx, &new, &memory::By::user())
        })
        .await
        .unwrap();
    drop(live);

    let live = open(dir.path(), kind, model).await;
    live.service
        .send(
            chat,
            "Without using any tool: what is my build robot called?",
        )
        .await
        .unwrap();
    finish(&live.store, chat).await;
    assert!(
        live.store
            .read(|conn| chats::get(conn, chat))
            .unwrap()
            .unwrap()
            .session
            .as_deref()
            == Some(native.as_str()),
        "the provider session changed after resume"
    );
    let own_rows = rows(&live.store, chat);
    let inputs: Vec<_> = own_rows
        .iter()
        .filter_map(|row| match row {
            Row::User { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        inputs,
        [
            "Reply with: hello",
            "Without using any tool: what is my build robot called?"
        ]
    );
    let answer = serde_json::to_string(&own_rows).unwrap();
    live.service.shutdown().await;
    assert!(
        answer.contains("Zanderpaw") && !answer.contains("Quibblewick"),
        "the resumed answer did not use the refreshed memory"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Claude Code profile"]
async fn claude_remembers_across_chats() {
    live_memory(AgentKind::Claude, CLAUDE_MODEL).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Codex profile"]
async fn codex_remembers_across_chats() {
    live_memory(AgentKind::Codex, CODEX_MODEL).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Claude Code profile"]
async fn claude_hears_of_changes_when_it_resumes() {
    live_resume(AgentKind::Claude, CLAUDE_MODEL).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Codex profile"]
async fn codex_hears_of_changes_when_it_resumes() {
    live_resume(AgentKind::Codex, CODEX_MODEL).await;
}

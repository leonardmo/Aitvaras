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

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::launch::{self, LaunchSpec, Profile};
use aitvaras_agents::{
    Agent, AgentKind, ProcessSpec, ProcessTransport, SessionStart, claude, codex,
};
use aitvaras_chat::{LaunchError, LaunchMode, Launcher};
use aitvaras_mesh::{DeviceId, MemoryNetwork};
use aitvaras_model::{ChatId, NoNotifier};
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::chats::{self, ChatStatus};
use aitvaras_testkit::record::{CLAUDE_MODEL, CODEX_MODEL, profile_home};
use aitvaras_viewmodels::{
    AgentSource, ChatAgent, ChatMode, Core, CoreConfig, MeshSetup, MoveOptions, MoveStarted,
    ProjectStorage,
};
use async_trait::async_trait;

const TURN: Duration = Duration::from_secs(180);

/// The installed CLIs, in the recording profile, on the cheapest models.
#[derive(Debug)]
struct Live;

#[async_trait]
impl Launcher for Live {
    async fn launch(
        &self,
        kind: AgentKind,
        cwd: &Path,
        start: SessionStart,
        mode: LaunchMode,
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        let failed = |e: String| LaunchError::Failed(e);
        let home = profile_home(kind).ok_or_else(|| failed("no HOME".into()))?;
        let profile = Profile {
            name: "recording".into(),
            home: Some(home.clone()),
            env: Vec::new(),
            mcp: launch::McpReach::default(),
        };
        let mut spec = LaunchSpec::new(cwd, profile);
        spec.policy = mode.policy();
        spec.model = Some(match kind {
            AgentKind::Claude => CLAUDE_MODEL.into(),
            AgentKind::Codex => CODEX_MODEL.into(),
        });
        if kind == AgentKind::Codex {
            spec.effort = Some("low".into());
        }
        let parent: Vec<(String, String)> = std::env::vars().collect();
        let path = std::env::var("PATH").ok();
        let user_home = std::env::var_os("HOME").map(PathBuf::from);
        let program = launch::locate(kind, path.as_deref(), user_home.as_deref(), &|p| {
            p.is_file()
        })
        .ok_or(LaunchError::NotInstalled(kind))?;
        let args = match kind {
            AgentKind::Claude => claude::arguments(&spec, &start),
            AgentKind::Codex => codex::arguments(&spec),
        };
        let host = aitvaras_agents::sandbox::Host {
            home: user_home,
            deny: Vec::new(),
        };
        if let Some(own) = aitvaras_agents::sandbox::own_home(kind, &spec, host.home.as_deref()) {
            let _ = launch::prepare_cli_home(kind, &own);
        }
        let transport = ProcessTransport::spawn(&ProcessSpec {
            program,
            args,
            cwd: cwd.to_path_buf(),
            env: launch::child_env(kind, &parent, &spec),
            sandbox: aitvaras_agents::sandbox::for_launch(kind, &spec, &host),
        })
        .map_err(|e| failed(e.to_string()))?;
        let transport = Arc::new(transport);
        let agent: Arc<dyn Agent> = match kind {
            AgentKind::Claude => Arc::new(
                claude::ClaudeAdapter::new(transport, cwd, Some(home))
                    .with_policy(spec.policy)
                    .with_mcp_reach(spec.mcp_reach()),
            ),
            AgentKind::Codex => Arc::new(codex::CodexAdapter::new(transport, spec)),
        };
        agent
            .start(start)
            .await
            .map_err(|e| failed(e.to_string()))?;
        Ok(agent)
    }
}

#[derive(Debug)]
struct Info(&'static str);

impl PeerHost for Info {
    fn app_version(&self) -> String {
        "0.0.0".into()
    }
    fn status(&self) -> StatusReport {
        StatusReport {
            name: self.0.into(),
            ..StatusReport::default()
        }
    }
}

struct Peer {
    core: Arc<Core>,
    mesh: aitvaras_mesh::MemoryMesh,
    dir: tempfile::TempDir,
}

async fn peer(net: &MemoryNetwork, n: u8, name: &'static str) -> Peer {
    let dir = tempfile::tempdir().unwrap();
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.agents = AgentSource::Custom {
        launcher: Arc::new(Live),
        input_ids: Arc::new(aitvaras_model::RandomIds),
    };
    config.home = Some(dir.path().join("home"));
    let core = Core::open(config, Arc::new(NoNotifier)).await.unwrap();
    let id = DeviceId::from_hex(&format!("{n:02x}").repeat(32)).unwrap();
    let (mesh, inbox) = net.join(id);
    core.attach_mesh(MeshSetup {
        network: Arc::new(mesh.clone()),
        inbox,
        peers_file: dir.path().join("peers.json"),
        info: Arc::new(Info(name)),
        serve_screens: name == "Server",
    })
    .unwrap();
    Peer { core, mesh, dir }
}

async fn until(what: &str, limit: Duration, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + limit;
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn status(peer: &Peer, chat: &str) -> Option<ChatStatus> {
    let id: ChatId = chat.parse().unwrap();
    peer.core
        .store()
        .read(|conn| chats::get(conn, id))
        .unwrap()
        .map(|c| c.status)
}

/// The text of the chat's last assistant message.
fn last_answer(peer: &Peer, chat: &str) -> String {
    let id: ChatId = chat.parse().unwrap();
    let rows = peer
        .core
        .store()
        .read(|conn| chats::range(conn, id, 0, u64::MAX >> 1))
        .unwrap();
    rows.iter()
        .rev()
        .filter_map(|r| serde_json::from_str::<serde_json::Value>(&r.json).ok())
        .find(|v| v["row"] == "assistant" && v["commentary"] != true)
        .and_then(|v| v["text"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

async fn idle(peer: &Peer, chat: &str) {
    until("the turn ends", TURN, || {
        matches!(status(peer, chat), Some(ChatStatus::Idle))
    })
    .await;
}

async fn moves_and_continues(agent: ChatAgent) {
    let net = MemoryNetwork::new();
    let server = peer(&net, 1, "Server").await;
    let mac = peer(&net, 2, "Mac").await;
    let link = server.mesh.open_pairing().encode();
    mac.core.pair(&link).await.unwrap();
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

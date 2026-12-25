//! The live suites' harness: the installed CLIs in the recording profile
//! (docs/TESTING.md, "Re-recording agent fixtures") on the cheapest
//! models, and cores to run them in.
#![allow(dead_code, clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::launch::{self, LaunchSpec, Profile};
use aitvaras_agents::{
    Agent, AgentKind, ProcessSpec, ProcessTransport, SessionStart, claude, codex,
};
use aitvaras_chat::{LaunchError, LaunchMode, Launcher};
use aitvaras_mesh::MemoryNetwork;
use aitvaras_model::{ChatId, NoNotifier};
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::chats::{self, ChatStatus};
use aitvaras_testkit::record::{CLAUDE_MODEL, CODEX_MODEL, profile_home};
use aitvaras_viewmodels::{AgentSource, Core, CoreConfig, MeshSetup};
use async_trait::async_trait;

pub const TURN: Duration = Duration::from_secs(180);

/// The installed CLIs, in the recording profile, on the cheapest models.
#[derive(Debug)]
pub struct Live;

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
            // Its model isn't an account's.
            AgentKind::Pi => return Err(LaunchError::NotInstalled(kind)),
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
            AgentKind::Pi => return Err(LaunchError::NotInstalled(kind)),
        };
        let host = aitvaras_agents::sandbox::Host {
            home: user_home,
            deny: Vec::new(),
            read: Vec::new(),
            ..Default::default()
        };
        let transport = ProcessTransport::spawn(&ProcessSpec {
            program,
            args,
            cwd: cwd.to_path_buf(),
            env: launch::child_env(kind, &parent, &spec),
            sandbox: aitvaras_agents::sandbox::for_launch(kind, &spec, &host),
            pi: None,
            model: None,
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
            AgentKind::Pi => return Err(LaunchError::NotInstalled(kind)),
        };
        agent
            .start(start)
            .await
            .map_err(|e| failed(e.to_string()))?;
        Ok(agent)
    }
}

#[derive(Debug)]
pub struct Info(&'static str);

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

pub struct Peer {
    pub core: Arc<Core>,
    pub mesh: aitvaras_mesh::MemoryMesh,
    pub dir: tempfile::TempDir,
}

pub async fn peer(net: &MemoryNetwork, name: &'static str) -> Peer {
    let dir = tempfile::tempdir().unwrap();
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.agents = AgentSource::Custom {
        launcher: Arc::new(Live),
        input_ids: Arc::new(aitvaras_model::RandomIds),
    };
    config.home = Some(dir.path().join("home"));
    let core = Core::open(config, Arc::new(NoNotifier)).await.unwrap();
    // A real key, so pairing can sign.
    let (mesh, inbox) = net.join_identity(aitvaras_mesh::DeviceIdentity::generate().unwrap());
    core.attach_mesh(MeshSetup {
        network: Arc::new(mesh.clone()),
        inbox,
        peers_file: dir.path().join("peers.json"),
        info: Arc::new(Info(name)),
        role: if name == "Server" {
            aitvaras_viewmodels::DeviceRole::Server
        } else {
            aitvaras_viewmodels::DeviceRole::Screen
        },
        serve_screens: true,
    })
    .unwrap();
    Peer { core, mesh, dir }
}

pub async fn until(what: &str, limit: Duration, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + limit;
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub fn status(peer: &Peer, chat: &str) -> Option<ChatStatus> {
    let id: ChatId = chat.parse().unwrap();
    peer.core
        .store()
        .read(|conn| chats::get(conn, id))
        .unwrap()
        .map(|c| c.status)
}

/// The text of the chat's last assistant message.
pub fn last_answer(peer: &Peer, chat: &str) -> String {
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

pub async fn idle(peer: &Peer, chat: &str) {
    until("the turn ends", TURN, || {
        matches!(status(peer, chat), Some(ChatStatus::Idle))
    })
    .await;
}

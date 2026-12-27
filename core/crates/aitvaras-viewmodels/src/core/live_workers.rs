//! Two real Codex sessions, separate temporary stores and an in-memory mesh.
//! Point AITVARAS_LIVE_HELPER at a built aitvaras-mcp in a directory
//! reachable by sandboxed chats. Uses the Codex recording profile and subscription
//! capacity, so run explicitly with --lib live_worker_reconnects -- --ignored.
#![allow(clippy::unwrap_used)]
use crate::{
    ChatAgent, ChatMode, Core, CoreConfig, GatewayHelper, MeshSetup, WorkerCard, WorkerEdit,
    WorkerState,
};
use aitvaras_agents::transcript::Row;
use aitvaras_mesh::{DeviceIdentity, MemoryMesh, MemoryNetwork, Mesh};
use aitvaras_model::{
    ChatId, NoNotifier, ProjectId,
    conversation::{Kind, Status},
};
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::{chats, workers};
use aitvaras_testkit::record::CODEX_MODEL;
use std::{sync::Arc, time::Duration};

#[derive(Debug)]
struct Info;
impl PeerHost for Info {
    fn app_version(&self) -> String {
        "1.0".into()
    }
    fn status(&self) -> StatusReport {
        StatusReport {
            name: "Test device".into(),
            ..Default::default()
        }
    }
}
struct Peer {
    core: Arc<Core>,
    mesh: MemoryMesh,
    _dir: tempfile::TempDir,
}
async fn peer(net: &MemoryNetwork) -> Peer {
    let dir = tempfile::tempdir().unwrap();
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    let kind = aitvaras_agents::AgentKind::Codex;
    config.recording_profile = Some((kind, aitvaras_testkit::record::profile_home(kind).unwrap()));
    config.gateway_helper = Some(GatewayHelper {
        program: std::env::var("AITVARAS_LIVE_HELPER").unwrap().into(),
        args: vec![],
    });
    let core = Core::open(config, Arc::new(NoNotifier)).await.unwrap();
    // Pairing signs records with the device's key (D9).
    let (mesh, inbox) = net.join_identity(DeviceIdentity::generate().unwrap());
    core.attach_mesh(MeshSetup {
        network: Arc::new(mesh.clone()),
        inbox,
        peers_file: dir.path().join("peers.json"),
        info: Arc::new(Info),
        role: crate::DeviceRole::Screen,
        serve_screens: true,
    })
    .unwrap();
    let list = core.refresh_agent_models(ChatAgent::Codex).await.unwrap();
    assert!(
        list.iter().any(|m| m.id == CODEX_MODEL),
        "recording model unavailable"
    );
    Peer {
        core,
        mesh,
        _dir: dir,
    }
}
impl Peer {
    async fn until(&self, label: &str, test: impl Fn() -> bool) {
        let mut rx = self.core.store().subscribe();
        tokio::time::timeout(Duration::from_secs(180), async {
            while !test() {
                let _ = rx.recv().await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("Timed out waiting for {label}"));
    }
    fn card(&self, a: ChatId) -> Option<WorkerCard> {
        self.core
            .store()
            .read(|c| workers::cards(c, a))
            .unwrap()
            .pop()
            .map(|s| serde_json::from_str(&s).unwrap())
    }
    fn idle(&self, id: ChatId) -> bool {
        self.core
            .store()
            .read(|c| chats::get(c, id))
            .unwrap()
            .is_some_and(|r| r.status == chats::ChatStatus::Idle && r.rows > 0)
    }
    fn received(&self, id: ChatId, kind: Kind) -> bool {
        self.core.store().read(|c|chats::range(c,id,1,100)).unwrap().iter().any(|row|{
            matches!(serde_json::from_str::<Row>(&row.json),Ok(Row::Conversation{message}) if message.draft.chat==id && message.draft.kind==kind && message.status==Status::Received)
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "uses the official Codex CLI and subscription"]
async fn live_worker_reconnects_and_replies() {
    let net = MemoryNetwork::new();
    let creator = peer(&net).await;
    let target = peer(&net).await;
    let device_id = creator
        .core
        .pair(&target.mesh.open_pairing().encode())
        .await
        .unwrap();
    let prompt = format!(
        "Call the tool aitvaras_subchat_options of the MCP server aitvaras, then call aitvaras_propose_subchat of that same server exactly once. Use only these two tools. Choose device {device_id}, codex, {CODEX_MODEL}, low effort, ask, no worktree. The brief is to wait for an arithmetic question. Explain the choice and end this turn immediately after proposing. Do not start a subagent or use shell commands."
    );
    let a: ChatId = creator
        .core
        .start_chat_with(
            &ProjectId::GENERAL.to_string(),
            ChatAgent::Codex,
            &prompt,
            Some(ChatMode::Ask),
            false,
            &[],
            Some(CODEX_MODEL.into()),
            Some("low".into()),
        )
        .await
        .unwrap()
        .parse()
        .unwrap();
    creator
        .until("worker draft", || {
            creator.card(a).is_some() || creator.idle(a)
        })
        .await;
    let c = creator.card(a).expect("agent proposed a worker");
    let b = c.id.parse().unwrap();
    let choice = c
        .choices
        .iter()
        .position(|v| {
            v.device == device_id
                && v.agent == ChatAgent::Codex
                && v.model == CODEX_MODEL
                && v.effort == "low"
        })
        .unwrap();
    net.set_online(target.mesh.local_id(), false);
    creator.core.decide_worker(&a.to_string(),&c.id,Some(WorkerEdit{brief:"Wait for a project request. End the first turn with Ready. When a project message asks for two plus three, call aitvaras_message_chat with kind reply, replyTo set to the message id, chat set to the creator id and text Five. Use no other tools.".into(),mode:ChatMode::Ask,worktree:false,choice:choice as u32})).await.unwrap();
    assert_eq!(creator.card(a).unwrap().state, WorkerState::Waiting);
    net.set_online(target.mesh.local_id(), true);
    target.until("independent worker", || target.idle(b)).await;
    creator
        .until("connection", || {
            creator.idle(a)
                && creator
                    .core
                    .store()
                    .read(|c| {
                        aitvaras_store::conversation::permission(c, ProjectId::GENERAL, a, b, None)
                    })
                    .unwrap()
                    .is_some()
        })
        .await;
    creator.core.send_message(&a.to_string(),&format!("Call aitvaras_message_chat once, kind request, chat {b}, text What is two plus three? Then end your turn and wait. On receiving an answer, acknowledge it without calling any tool.")).await.unwrap();
    target
        .until("request", || target.received(b, Kind::Request))
        .await;
    creator
        .until("reply", || creator.received(a, Kind::Reply))
        .await;
}

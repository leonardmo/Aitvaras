//! Real sessions, separate temporary stores and an in-memory mesh. The second
//! test (`--lib live_two_subchats -- --ignored`) also runs Claude Code.
//! Point AITVARAS_LIVE_HELPER at a built aitvaras-mcp in a directory
//! reachable by sandboxed chats. Uses the Codex recording profile and subscription
//! capacity, so run explicitly with --lib live_worker_reconnects -- --ignored.
#![allow(clippy::unwrap_used)]
use crate::{
    ChatAgent, ChatMode, Core, CoreConfig, GatewayHelper, MeshSetup, SubchatRow, SubchatsListener,
    SubchatsPatch, TranscriptItem, WorkerCard, WorkerEdit, WorkerState,
};
use aitvaras_agents::transcript::Row;
use aitvaras_mesh::{DeviceIdentity, MemoryMesh, MemoryNetwork, Mesh};
use aitvaras_model::{
    ChatId, NoNotifier, ProjectId,
    conversation::{Kind, Status},
};
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::{chats, workers};
use aitvaras_testkit::record::{CLAUDE_MODEL, CODEX_MODEL};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::Duration,
};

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
async fn peer(net: &MemoryNetwork, agent: ChatAgent, model: &str) -> Peer {
    let dir = tempfile::tempdir().unwrap();
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    let kind = match agent {
        ChatAgent::ClaudeCode => aitvaras_agents::AgentKind::Claude,
        _ => aitvaras_agents::AgentKind::Codex,
    };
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
    let list = core.refresh_agent_models(agent).await.unwrap();
    assert!(
        list.iter().any(|m| m.id.contains(model)),
        "recording model unavailable: {:?}",
        list.iter().map(|m| &m.id).collect::<Vec<_>>()
    );
    Peer {
        core,
        mesh,
        _dir: dir,
    }
}
/// Pairs them, and lets the first one use the second (D35).
async fn pair(user: &Peer, used: &Peer) -> String {
    let code = used.mesh.open_pairing().encode();
    let id = user.core.pair(&code).await.unwrap();
    let from = user.mesh.local_id().to_hex();
    used.core
        .set_device_access(&from, true, None)
        .await
        .unwrap();
    id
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
    /// The transcript, to see why a run failed.
    fn rows(&self, id: ChatId) -> Vec<String> {
        let rows = self.core.store().read(|c| chats::range(c, id, 1, 200));
        rows.unwrap().into_iter().map(|row| row.json).collect()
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
    let creator = peer(&net, ChatAgent::Codex, CODEX_MODEL).await;
    let target = peer(&net, ChatAgent::Codex, CODEX_MODEL).await;
    let device_id = pair(&creator, &target).await;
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

/// What the parent's screen shows of the subchats on one device.
#[derive(Default)]
struct Shown(Mutex<Vec<SubchatRow>>, tokio::sync::Notify);
impl SubchatsListener for Shown {
    fn on_patches(&self, patches: Vec<SubchatsPatch>) {
        let mut rows = self.0.lock().unwrap();
        for patch in patches {
            match patch {
                SubchatsPatch::Reset { subchats } => *rows = subchats,
                SubchatsPatch::Insert { index, subchat } => rows.insert(index as usize, subchat),
                SubchatsPatch::Remove { index } => drop(rows.remove(index as usize)),
                SubchatsPatch::Update { index, subchat } => rows[index as usize] = subchat,
            }
        }
        self.1.notify_waiters();
    }
}
impl Shown {
    fn cards(&self) -> Vec<String> {
        let rows = self.0.lock().unwrap();
        rows.iter()
            .flat_map(|row| &row.cards)
            .filter_map(|card| match &card.item {
                TranscriptItem::Approval {
                    card_id: Some(id), ..
                } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }
    fn steps(&self) -> Vec<String> {
        let rows = self.0.lock().unwrap();
        rows.iter().map(|row| row.step.clone()).collect()
    }
}

/// #595, "Fixed when": two subchats, one here and one on another device, are
/// followed and their approvals answered from the parent, and both results
/// reach it without the user doing anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "uses the official Codex and Claude Code CLIs and subscriptions"]
async fn live_two_subchats_report_to_their_parent() {
    let net = MemoryNetwork::new();
    let here = peer(&net, ChatAgent::Codex, CODEX_MODEL).await;
    let there = peer(&net, ChatAgent::ClaudeCode, CLAUDE_MODEL).await;
    let there_id = pair(&here, &there).await;
    let prompt = "Call the tool aitvaras_subchat_options of the MCP server aitvaras, then call aitvaras_propose_subchat of that same server exactly twice, for two subchats: the first on this device, the second on the other one, both in ask mode without a worktree. Their briefs are 'Reply with the word Apple' and 'Reply with the word Pear'. Use only these two tools, then end your turn at once. Do not wait for the subchats: each one's result comes to you as a message. When you have both results, answer with one line that starts with RESULTS and names both words.";
    let parent: ChatId = here
        .core
        .start_chat_with(
            &ProjectId::GENERAL.to_string(),
            ChatAgent::Codex,
            prompt,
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
    let cards = || -> Vec<WorkerCard> {
        let read = here.core.store().read(|c| workers::cards(c, parent));
        let cards = read.unwrap();
        cards
            .iter()
            .map(|card| serde_json::from_str(card).unwrap())
            .collect()
    };
    here.until("both cards", || cards().len() == 2 || here.idle(parent))
        .await;
    let drafts = cards();
    assert_eq!(
        drafts.len(),
        2,
        "the agent proposed both: {:#?}",
        here.rows(parent)
    );

    let id = parent.to_string();
    let (mine, theirs) = (Arc::new(Shown::default()), Arc::new(Shown::default()));
    let remote = here.core.on(&there_id).unwrap();
    let _mine = here.core.subscribe_subchats(&id, mine.clone()).unwrap();
    let _theirs = remote.subscribe_subchats(&id, theirs.clone());

    // The user changes the text and picks the device and the model.
    for (n, card) in drafts.iter().enumerate() {
        let (away, model, word) = [(false, CODEX_MODEL, "Apple"), (true, CLAUDE_MODEL, "Pear")][n];
        let choice = card
            .choices
            .iter()
            .position(|c| {
                (c.device == there_id) == away
                    && c.model.contains(model)
                    && (away || c.effort == "low")
            })
            .unwrap_or_else(|| panic!("{model} is not among {:?}", card.choices));
        let brief = format!(
            "Run exactly this shell command and nothing else: echo {word} > {word}.txt\nThen end with one line: the word {word}."
        );
        let edit = WorkerEdit {
            brief,
            mode: ChatMode::Ask,
            worktree: false,
            choice: choice as u32,
        };
        let core = &here.core;
        core.decide_worker(&id, &card.id, Some(edit)).await.unwrap();
    }

    let reported = || {
        let rows = here.core.store().read(|c| chats::range(c, parent, 1, 200));
        let rows = rows.unwrap();
        let done = rows.iter().any(|row| {
            matches!(serde_json::from_str::<Row>(&row.json), Ok(Row::Assistant { text, .. })
                if text.contains("RESULTS") && text.contains("Apple") && text.contains("Pear"))
        });
        done && here.idle(parent)
    };
    // From here on, only the approvals are answered, all from the parent.
    let mut answered = [HashSet::new(), HashSet::new()];
    let mut seen = HashSet::new();
    let ended = tokio::time::timeout(Duration::from_secs(300), async {
        let mut changes = here.core.store().subscribe();
        while !reported() {
            for step in mine.steps() {
                seen.insert(format!("here: {step}"));
            }
            for step in theirs.steps() {
                seen.insert(format!("there: {step}"));
            }
            for card in mine.cards() {
                if answered[0].insert(card.clone()) {
                    here.core.approve(&card, false).await.unwrap();
                }
            }
            for card in theirs.cards() {
                if answered[1].insert(card.clone()) {
                    remote.approve(&card, false).await.unwrap();
                }
            }
            tokio::select! {
                _ = changes.recv() => {}
                () = mine.1.notified() => {}
                () = theirs.1.notified() => {}
                // A delivery between the look and the wait.
                () = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
    })
    .await;
    println!("steps shown: {seen:#?}\nanswered: {answered:?}");
    assert!(
        ended.is_ok(),
        "both results reach the parent: {:#?}",
        here.rows(parent)
    );
    assert!(
        answered.iter().all(|cards| !cards.is_empty()),
        "each subchat's approval was answered from the parent"
    );
}

//! Moving a chat between devices over the in-memory mesh (#162): a "Mac"
//! core hands chats to a "server" core in each storage mode, every step of
//! the handover fails once (exactly one device owns the chat afterwards),
//! and the attacks on that path fail.
#![allow(clippy::unwrap_used)]

mod approving;
mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use aitvaras_mesh::{
    DeviceId, MemoryMesh, MemoryNetwork, Mesh, MeshError, PairingLink, VersionCheck,
};
use aitvaras_model::ChatId;
use aitvaras_peer::protocol::{Envelope, Request, Response};
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::chats;
use aitvaras_store::moves::{self, MoveState, Role};
use aitvaras_testkit::{ManualClock, RecordingNotifier, SequentialIds};
use aitvaras_viewmodels::{
    AgentSource, ChatAgent, ChatMode, Core, CoreConfig, MeshSetup, MoveOptions, MoveStarted,
    Network, NewChatsRunOn, ProjectStorage,
};
use async_trait::async_trait;
use common::ProjectsMirror;
use common::chat::{FakeLauncher, message};

/// Device `n`'s key, the same every time it's asked for.
fn key(n: u8) -> aitvaras_mesh::DeviceIdentity {
    static KEYS: Mutex<std::collections::BTreeMap<u8, aitvaras_mesh::MemorySecretStore>> =
        Mutex::new(std::collections::BTreeMap::new());
    // Made under the lock: tests in one process share the keys.
    let mut keys = KEYS.lock().unwrap();
    aitvaras_mesh::DeviceIdentity::load_or_create(keys.entry(n).or_default()).unwrap()
}

fn device(n: u8) -> DeviceId {
    DeviceId::from_hex(&format!("{n:02x}").repeat(32)).unwrap()
}

#[derive(Debug)]
struct Info(&'static str);

impl PeerHost for Info {
    fn app_version(&self) -> String {
        "1.0.0".into()
    }
    fn status(&self) -> StatusReport {
        StatusReport {
            name: self.0.into(),
            ..StatusReport::default()
        }
    }
}

/// A rule that makes one kind of request fail: before it's delivered, or
/// after (the answer is lost).
#[derive(Clone, Debug)]
struct Rule {
    needle: String,
    lose_reply: bool,
    times: usize,
}

#[derive(Debug)]
struct BundlePrefix {
    offset: u64,
    bytes_on_disk: Option<u64>,
}

/// The in-memory mesh with failures on demand.
#[derive(Clone, Debug)]
struct Faulty {
    inner: MemoryMesh,
    rules: Arc<Mutex<Vec<Rule>>>,
    bundle_offers: Arc<Mutex<Vec<u64>>>,
    bundle_prefixes: Arc<Mutex<Vec<BundlePrefix>>>,
    moves_dir: PathBuf,
    /// Every request this device sent and every answer it got, as text.
    seen: Arc<Mutex<Vec<String>>>,
    /// Breaks the signatures in answers this device gets.
    forge: Arc<std::sync::atomic::AtomicBool>,
    /// Requests of this kind wait as long as it's set.
    held: Arc<Mutex<Option<String>>>,
}

impl Faulty {
    fn hold(&self, kind: Option<&str>) {
        *self.held.lock().unwrap() = kind.map(|kind| format!("\"type\":\"{kind}\""));
    }

    fn holds(&self, body: &[u8]) -> bool {
        let text = String::from_utf8_lossy(body);
        let held = self.held.lock().unwrap();
        held.as_ref().is_some_and(|kind| text.contains(kind))
    }

    /// The next `times` requests whose body names `kind` (an app message
    /// type such as `moveReady`) fail.
    fn fail(&self, kind: &str, lose_reply: bool, times: usize) {
        self.rules.lock().unwrap().push(Rule {
            needle: format!("\"type\":\"{kind}\""),
            lose_reply,
            times,
        });
    }

    fn hit(&self, body: &[u8]) -> Option<bool> {
        let text = String::from_utf8_lossy(body);
        let mut rules = self.rules.lock().unwrap();
        let rule = rules
            .iter_mut()
            .find(|r| r.times > 0 && text.contains(&r.needle))?;
        rule.times -= 1;
        Some(rule.lose_reply)
    }
}

#[async_trait]
impl Mesh for Faulty {
    fn local_id(&self) -> DeviceId {
        self.inner.local_id()
    }
    async fn request_with_check(
        &self,
        to: DeviceId,
        body: Vec<u8>,
        deadline: Duration,
    ) -> Result<(Vec<u8>, VersionCheck), MeshError> {
        if let Ok(Envelope {
            body: Request::App { body: app },
            ..
        }) = serde_json::from_slice::<Envelope<Request>>(&body)
        {
            if let Some(bytes) = app
                .pointer("/offer/files/bundle/bytes")
                .and_then(|v| v.as_u64())
            {
                self.bundle_offers.lock().unwrap().push(bytes);
            }
            if app["type"] == "moveFetch" && app["part"] == "bundle" {
                let id = uuid::Uuid::parse_str(app["id"].as_str().unwrap()).unwrap();
                let offset = app["offset"].as_u64().unwrap();
                let path = self.moves_dir.join(id.to_string()).join("chat.bundle");
                let bytes_on_disk = std::fs::metadata(path).ok().map(|file| file.len());
                self.bundle_prefixes.lock().unwrap().push(BundlePrefix {
                    offset,
                    bytes_on_disk,
                });
            }
        }
        self.seen
            .lock()
            .unwrap()
            .push(String::from_utf8_lossy(&body).into_owned());
        while self.holds(&body) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        match self.hit(&body) {
            None => {
                let mut reply = self.inner.request_with_check(to, body, deadline).await;
                if self.forge.load(std::sync::atomic::Ordering::Relaxed)
                    && let Ok((bytes, _)) = &mut reply
                {
                    let text =
                        String::from_utf8_lossy(bytes).replace("\"sig\":\"", "\"sig\":\"AAAA");
                    *bytes = text.into_bytes();
                }
                if let Ok((reply, _)) = &reply {
                    self.seen
                        .lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(reply).into_owned());
                }
                reply
            }
            Some(false) => Err(MeshError::Protocol("dropped before delivery".into())),
            Some(true) => {
                let _ = self.inner.request(to, body, deadline).await;
                Err(MeshError::Protocol("the answer was lost".into()))
            }
        }
    }
    async fn send(&self, to: DeviceId, body: Vec<u8>, deadline: Duration) -> Result<(), MeshError> {
        self.inner.send(to, body, deadline).await
    }
    fn is_checked(&self, to: &DeviceId) -> bool {
        self.inner.is_checked(to)
    }
    fn sign(&self, message: &[u8]) -> Option<aitvaras_mesh::Signature> {
        self.inner.sign(message)
    }
}

#[async_trait]
impl Network for Faulty {
    async fn pair(&self, link: &PairingLink) -> Result<(), MeshError> {
        self.inner.pair(link).await
    }
    fn revoke(&self, id: &DeviceId) {
        self.inner.trust().revoke(id);
    }
    fn hold_pairings(&self) {
        self.inner.trust().hold_pairings();
    }
    fn wait(&self, id: DeviceId) {
        self.inner.trust().wait(id);
    }
    fn waiting(&self) -> Vec<DeviceId> {
        self.inner.trust().waiting()
    }
    fn pin(&self, id: DeviceId) {
        self.inner.trust().pin(id);
    }
    fn open_pairing(&self) -> Result<PairingLink, MeshError> {
        Network::open_pairing(&self.inner)
    }
    fn close_pairing(&self) {
        Network::close_pairing(&self.inner);
    }
    fn pairing_window(&self) -> tokio::sync::watch::Receiver<Option<tokio::time::Instant>> {
        Network::pairing_window(&self.inner)
    }
    fn pinned(&self) -> Vec<DeviceId> {
        self.inner.trust().pinned()
    }
    fn set_addrs(&self, _id: DeviceId, _addrs: Vec<std::net::SocketAddr>) {}
}

struct Peer {
    core: Arc<Core>,
    mesh: Faulty,
    launcher: Arc<FakeLauncher>,
    dir: tempfile::TempDir,
}

impl Peer {
    fn id(&self) -> String {
        self.mesh.local_id().to_hex()
    }

    fn store(&self) -> &aitvaras_store::Store {
        self.core.store()
    }

    fn owns(&self, chat: &str) -> bool {
        let chat: ChatId = chat.parse().unwrap();
        self.store()
            .read(|conn| chats::get(conn, chat))
            .unwrap()
            .is_some()
    }

    fn status(&self, chat: &str) -> Option<chats::ChatStatus> {
        let chat: ChatId = chat.parse().unwrap();
        self.store()
            .read(|conn| chats::get(conn, chat))
            .unwrap()
            .map(|r| r.status)
    }

    fn arriving(&self, chat: &str) -> bool {
        let chat: ChatId = chat.parse().unwrap();
        self.store()
            .read(|conn| moves::arriving(conn, chat))
            .unwrap()
            .is_some()
    }

    fn rows(&self, chat: &str) -> Vec<String> {
        let chat: ChatId = chat.parse().unwrap();
        self.store()
            .read(|conn| {
                let record = chats::get(conn, chat)?.unwrap();
                chats::range(conn, chat, 1, record.rows)
            })
            .unwrap()
            .into_iter()
            .map(|r| r.json)
            .collect()
    }

    fn catch_up(&self, chat: &str) -> Option<String> {
        let chat: ChatId = chat.parse().unwrap();
        self.store()
            .read(|conn| moves::catch_up(conn, chat))
            .unwrap()
    }

    fn moves(&self, role: Role) -> Vec<MoveState> {
        self.store()
            .read(|conn| {
                moves::in_states(
                    conn,
                    role,
                    &[
                        MoveState::Offered,
                        MoveState::Committed,
                        MoveState::Aborted,
                        MoveState::Staged,
                        MoveState::Ready,
                        MoveState::Owned,
                        MoveState::Dropped,
                    ],
                )
            })
            .unwrap()
            .into_iter()
            .map(|m| m.state)
            .collect()
    }
}

async fn peer(net: &MemoryNetwork, n: u8, name: &'static str, timeout: Duration) -> Peer {
    let dir = tempfile::tempdir().unwrap();
    let launcher = Arc::new(FakeLauncher::default());
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.frame = Duration::from_millis(1);
    config.clock = Some(ManualClock::new());
    config.ids = Some(SequentialIds::with_prefix(u64::from(n)));
    config.agents = AgentSource::Custom {
        launcher: launcher.clone(),
        input_ids: SequentialIds::with_prefix(100 + u64::from(n)),
    };
    config.home = Some(dir.path().join("home"));
    config.move_timeout = timeout;
    config.move_retry = Duration::from_millis(50);
    let core = Core::open(config, RecordingNotifier::new()).await.unwrap();
    // A real key, so Moves sign their handovers: the same one for the same
    // number, as a device's key survives a wiped database.
    let (inner, inbox) = net.join_identity(key(n));
    let mesh = Faulty {
        inner,
        rules: Arc::default(),
        bundle_offers: Arc::default(),
        bundle_prefixes: Arc::default(),
        moves_dir: dir.path().join("moves"),
        seen: Arc::default(),
        forge: Arc::default(),
        held: Arc::default(),
    };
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
    Peer {
        core,
        mesh,
        launcher,
        dir,
    }
}

/// A server and a Mac, paired, with a project both know.
async fn pair_with(timeout: Duration) -> (Peer, Peer, MemoryNetwork, String) {
    let net = MemoryNetwork::new();
    let server = peer(&net, 1, "Server", timeout).await;
    let mac = peer(&net, 2, "Mac", timeout).await;
    let link = server.mesh.inner.open_pairing().encode();
    mac.core.pair(&link).await.unwrap();
    approving::may_use_each_other(&[&server.core, &mac.core]).await;
    let project = mac.core.create_project("Site").await.unwrap().id;
    let p: aitvaras_model::ProjectId = project.parse().unwrap();
    eventually(|| {
        server
            .store()
            .read(|conn| aitvaras_store::ops::get_project(conn, p))
            .unwrap()
            .is_some()
    })
    .await;
    (server, mac, net, project)
}

async fn pair() -> (Peer, Peer, MemoryNetwork, String) {
    pair_with(Duration::from_secs(10)).await
}

/// Waits until `done` holds; 10 s at most.
async fn eventually(done: impl FnMut() -> bool) {
    within(Duration::from_secs(10), done).await;
}

async fn within(wait: Duration, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + wait;
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "timed out");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Sets the project's storage and waits until the other device has it.
async fn set_storage(mac: &Peer, server: &Peer, project: &str, storage: ProjectStorage) {
    mac.core
        .set_project_storage(project, storage.clone())
        .await
        .unwrap();
    let p: aitvaras_model::ProjectId = project.parse().unwrap();
    let wanted: aitvaras_model::StorageMode = storage.into();
    eventually(|| {
        server
            .store()
            .read(|conn| aitvaras_store::ops::project_settings(conn, p))
            .unwrap()
            .storage
            == wanted
    })
    .await;
}

fn folder(peer: &Peer, name: &str) -> PathBuf {
    let path = peer.dir.path().join(name);
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, text).unwrap();
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

/// A chat on the Mac with one finished turn: "Fix it" / "Done: fixed".
async fn chat_on(mac: &Peer, project: &str) -> String {
    chat_with(mac, project, ChatAgent::ClaudeCode).await
}

async fn chat_with(mac: &Peer, project: &str, agent: ChatAgent) -> String {
    let before = mac.launcher.launched();
    let chat = mac
        .core
        .start_chat_in_mode(project, agent, "Fix it", ChatMode::Ask)
        .await
        .unwrap();
    eventually(|| mac.launcher.launched() > before).await;
    let agent = mac.launcher.latest().await;
    // The agent runs a moment before it gets the message.
    eventually(|| agent.sent().len() == 1).await;
    agent.emit(message("m1", "Done: fixed"));
    agent.end_turn();
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Idle)).await;
    chat
}

/// A linked-folder project with the same file on both devices.
async fn linked(mac: &Peer, server: &Peer, project: &str) {
    set_storage(mac, server, project, ProjectStorage::LinkedFolder).await;
    for peer in [mac, server] {
        let dir = folder(peer, "site");
        write(&dir.join("index.html"), "<h1>hi</h1>");
        peer.core
            .set_project_folder(project, Some(dir.to_string_lossy().into()))
            .await
            .unwrap();
    }
}

/// Full access doesn't travel: an Ask chat moved while in it arrives in
/// Ask, not in Auto.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_moved_in_full_access_arrives_in_the_mode_before_it() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    mac.core
        .set_chat_mode(&chat, ChatMode::FullAccess)
        .await
        .unwrap();
    let started = mac
        .core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    assert_eq!(started, MoveStarted::Moved);
    eventually(|| server.owns(&chat)).await;
    let record = server
        .store()
        .read(|conn| chats::get(conn, chat.parse().unwrap()))
        .unwrap()
        .unwrap();
    assert_eq!(record.mode, aitvaras_model::Mode::Ask);
    assert_eq!(record.full_access_until_ms, None);
}

/// Nor does leaving the sandbox on a local model: there the chat asks again,
/// and a new Full access starts inside.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_local_chat_moved_from_outside_the_sandbox_arrives_inside() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_with(&mac, &project, ChatAgent::Pi).await;
    let id: aitvaras_model::ChatId = chat.parse().unwrap();
    let record = |peer: &Peer| {
        let found = peer.store().read(move |conn| chats::get(conn, id));
        found.unwrap().unwrap()
    };
    mac.core.set_full_access(&chat, true).await.unwrap();
    mac.core.set_leaves_sandbox(&chat, true).await.unwrap();
    assert!(!record(&mac).sandboxed());
    let started = mac
        .core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    assert_eq!(started, MoveStarted::Moved);
    eventually(|| server.owns(&chat)).await;
    assert_eq!(record(&server).mode, aitvaras_model::Mode::Ask);
    assert!(record(&server).sandboxed());
    server.core.set_full_access(&chat, true).await.unwrap();
    assert!(record(&server).sandboxed() && record(&server).may_leave_sandbox());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_linked_folder_chat_moves_with_its_mode_and_a_catch_up() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;

    let preview = mac
        .core
        .preview_move(&chat, &server.id(), None)
        .await
        .unwrap();
    assert_eq!(preview.refused, None);
    assert_eq!(preview.differences, None, "the folders match");
    let started = mac
        .core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    assert_eq!(started, MoveStarted::Moved);

    eventually(|| server.owns(&chat)).await;
    assert!(!mac.owns(&chat), "exactly one owner");
    assert_eq!(mac.moves(Role::Source), [MoveState::Committed]);
    assert_eq!(server.moves(Role::Target), [MoveState::Owned]);
    let rows = server.rows(&chat);
    assert!(rows[0].contains("Fix it") && rows[1].contains("Done: fixed"));
    assert!(rows.last().unwrap().contains("moved from Mac to Server"));
    let record = server
        .store()
        .read(|conn| chats::get(conn, chat.parse().unwrap()))
        .unwrap()
        .unwrap();
    assert_eq!(
        record.mode,
        aitvaras_model::Mode::Ask,
        "the mode moved along"
    );
    assert_eq!(record.session, None, "a fresh native session");

    // The first turn there gets the catch-up after the fact line, once.
    server.core.send_message(&chat, "Go on").await.unwrap();
    let agent = server.launcher.latest().await;
    eventually(|| !agent.catch_ups().is_empty()).await;
    let first = agent.catch_ups()[0].clone().unwrap();
    assert!(first.starts_with("[Aitvaras] You run on Server"), "{first}");
    assert!(first.contains("moved from Mac to Server"), "{first}");
    assert!(first.contains("User: Fix it") && first.contains("Agent: Done: fixed"));
    eventually(|| server.catch_up(&chat).is_none()).await;
    agent.end_turn();
    eventually(|| server.status(&chat) == Some(chats::ChatStatus::Idle)).await;
    server.core.send_message(&chat, "And now?").await.unwrap();
    eventually(|| agent.catch_ups().len() == 2).await;
    let second = agent.catch_ups()[1].clone().unwrap();
    assert!(!second.contains("moved from"), "the note goes out once");

    // Both sides logged it.
    for (peer, needle) in [(&mac, "Move"), (&server, "Take")] {
        let hits = peer.core.search_activity(needle.into(), 10).await.unwrap();
        assert_eq!(hits.hits.len(), 1, "{needle}");
    }
}

/// The chat goes on with its model, effort and the kind it follows, as far
/// as the other device's CLI offers them: else with the newest of the kind,
/// else with that CLI's default.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chats_model_moves_along_as_far_as_the_other_device_has_it() {
    let model = |id: &str, kind: Option<&str>, efforts: &[&str]| aitvaras_agents::ModelInfo {
        id: id.into(),
        aliases: kind.map(Into::into).into_iter().collect(),
        name: id.into(),
        description: String::new(),
        efforts: efforts.iter().map(|e| (*e).into()).collect(),
        default_effort: efforts.first().map(|e| (*e).into()),
        default: false,
        more: false,
    };
    let here = vec![
        model("other", None, &["low"]),
        model("big-1", Some("big"), &["low", "high"]),
    ];
    for (there, expected) in [
        (here.clone(), ("big-1", "high", "big")),
        // An effort it doesn't have there is that model's own.
        (
            vec![
                model("other", None, &[]),
                model("big-1", Some("big"), &["low"]),
            ],
            ("big-1", "low", "big"),
        ),
        (
            vec![
                model("other", None, &["low"]),
                model("big-2", Some("big"), &["low", "high"]),
                model("big-1", None, &["low", "high"]),
            ],
            ("big-1", "high", "big"),
        ),
        (
            vec![
                model("other", None, &[]),
                model("big-2", Some("big"), &["low", "high"]),
            ],
            ("big-2", "high", "big"),
        ),
        (vec![model("other", None, &["low"])], ("", "", "")),
        (Vec::new(), ("", "", "")),
    ] {
        let (server, mac, _net, project) = pair().await;
        linked(&mac, &server, &project).await;
        for (peer, models) in [(&mac, &here), (&server, &there)] {
            peer.launcher.models.lock().unwrap().clone_from(models);
            let _ = peer.core.refresh_agent_models(ChatAgent::ClaudeCode).await;
        }
        let chat = chat_on(&mac, &project).await;
        mac.core
            .set_chat_model(&chat, "big-1", "high")
            .await
            .unwrap();
        let started = mac
            .core
            .move_chat(&chat, &server.id(), MoveOptions::default())
            .await
            .unwrap();
        assert_eq!(started, MoveStarted::Moved);
        eventually(|| server.owns(&chat)).await;
        let id: ChatId = chat.parse().unwrap();
        let (record, kind) = server
            .store()
            .read(move |conn| Ok((chats::get(conn, id)?, chats::model_kind(conn, id)?)))
            .unwrap();
        let record = record.unwrap();
        let ids: Vec<&str> = there.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            (record.model.as_str(), record.effort.as_str(), kind.as_str()),
            expected,
            "where it offers {ids:?}"
        );
    }
}

/// The chat's queue and wake-ups move with it (chat.md, "Queue",
/// "Wake-ups and schedules"); the source keeps none of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chats_queue_and_wakeups_move_with_it() {
    use aitvaras_store::turns::{self, TriggerKind};
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    let id: ChatId = chat.parse().unwrap();
    mac.core.stop_chat(&chat).await.unwrap();
    let due = mac.store().now_ms() + 600_000;
    mac.store()
        .write(move |ctx| {
            // Held while edited, so it waits here instead of going out.
            let waiting = turns::enqueue(ctx, id, "Then add tests")?;
            turns::set_held(ctx, id, waiting, true)?;
            turns::add_trigger(
                ctx,
                id,
                &TriggerKind::Wakeup {
                    prompt: "Check CI.".into(),
                },
                Some(due),
            )?;
            Ok(())
        })
        .await
        .unwrap();

    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(|| server.owns(&chat)).await;

    assert!(
        server
            .store()
            .read(|c| chats::get(c, id))
            .unwrap()
            .unwrap()
            .automation_paused
    );
    let queue = server.store().read(|conn| turns::queue(conn, id)).unwrap();
    assert_eq!(
        queue
            .iter()
            .map(|q| (q.text.as_str(), q.held))
            .collect::<Vec<_>>(),
        [("Then add tests", false)]
    );
    assert_eq!(
        server
            .store()
            .read(|conn| turns::wakeups(conn, id))
            .unwrap(),
        [(Some(due), "Check CI.".to_owned())]
    );
    assert!(
        mac.store()
            .read(|conn| turns::queue(conn, id))
            .unwrap()
            .is_empty()
    );
    assert!(
        mac.store()
            .read(|conn| turns::wakeups(conn, id))
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_linked_folder_that_differs_asks_first_and_the_catch_up_lists_it() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    write(&folder(&mac, "site").join("new.css"), "body {}");
    write(&folder(&server, "site").join("index.html"), "<h1>old</h1>!");
    let chat = chat_on(&mac, &project).await;

    let preview = mac
        .core
        .preview_move(&chat, &server.id(), None)
        .await
        .unwrap();
    let differences = preview.differences.unwrap();
    assert_eq!(
        (
            differences.differ,
            differences.missing_on_target,
            differences.only_on_target
        ),
        (1, 1, 0)
    );
    assert_eq!(differences.paths, ["index.html", "new.css"]);
    let refused = mac
        .core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("differs"), "{refused}");
    assert!(mac.owns(&chat) && mac.status(&chat) == Some(chats::ChatStatus::Idle));

    mac.core
        .move_chat(
            &chat,
            &server.id(),
            MoveOptions {
                folder: None,
                move_anyway: true,
                prepare: false,
            },
        )
        .await
        .unwrap();
    eventually(|| server.owns(&chat)).await;
    let note = server.catch_up(&chat).unwrap();
    assert!(
        note.contains("2 files differed") && note.contains("new.css"),
        "{note}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_on_one_device_never_moves_and_runs_only_there() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    set_storage(
        &mac,
        &server,
        &project,
        ProjectStorage::OneDevice { device: mac.id() },
    )
    .await;
    let preview = mac
        .core
        .preview_move(&chat, &server.id(), None)
        .await
        .unwrap();
    assert!(preview.refused.unwrap().contains("one device"));
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap_err();
    assert!(mac.owns(&chat) && !server.owns(&chat));
    // The server can't start one there either.
    let error = server
        .core
        .start_chat(&project, ChatAgent::Codex, "Hi")
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("live on another device"),
        "{error}"
    );
    // A device that isn't paired can't be named.
    mac.core
        .set_project_storage(
            &project,
            ProjectStorage::OneDevice {
                device: device(9).to_hex(),
            },
        )
        .await
        .unwrap_err();
}

/// The phone creates a project for another device, and every device knows
/// which one, so a new chat starts there (projects.md).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_keeps_the_device_it_was_started_for() {
    use aitvaras_viewmodels::{NewProject, NewProjectFolder};
    let (server, mac, _net, general) = pair().await;
    let new = |device: Option<String>| NewProject {
        name: "Garden".into(),
        instructions: String::new(),
        folder: NewProjectFolder::Elsewhere,
        device,
    };
    let row = mac
        .core
        .create_project_with(new(Some(server.id())))
        .await
        .unwrap();
    assert_eq!(row.created_on, Some(server.id()));
    // The project's row says so, too: new chats go by it.
    let mirror = ProjectsMirror::new();
    let _sub = mac.core.subscribe_projects(mirror.clone());
    mirror
        .deliveries
        .until(|| {
            let rows = mirror.rows.lock().unwrap();
            rows.iter()
                .any(|r| r.id == row.id && r.created_on == Some(server.id()))
        })
        .await;
    let created_on = |id: &str| {
        let id: aitvaras_model::ProjectId = id.parse().unwrap();
        server
            .store()
            .read(|conn| aitvaras_store::ops::project_settings(conn, id))
            .unwrap()
            .created_on
    };
    eventually(|| created_on(&row.id) == Some(server.id())).await;
    assert_eq!(created_on(&general), None);

    let folder = tempfile::tempdir().unwrap();
    let own = NewProject {
        folder: NewProjectFolder::Existing {
            path: folder.path().to_string_lossy().into_owned(),
        },
        ..new(None)
    };
    let own = mac.core.create_project_with(own).await.unwrap();
    assert_eq!(own.created_on, Some(mac.id()));

    // A device that isn't paired can't be named, and nothing is created.
    mac.core
        .create_project_with(new(Some(device(9).to_hex())))
        .await
        .unwrap_err();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn new_chats_run_on_replicates_and_names_only_known_devices() {
    let (server, mac, _net, project) = pair().await;
    mac.core
        .set_project_runs_on(
            &project,
            NewChatsRunOn::Device {
                device: server.id(),
            },
        )
        .await
        .unwrap();
    let p: aitvaras_model::ProjectId = project.parse().unwrap();
    eventually(|| {
        server
            .store()
            .read(|conn| aitvaras_store::ops::project_settings(conn, p))
            .unwrap()
            .runs_on
            == aitvaras_model::RunsOn::Device {
                device: server.id(),
            }
    })
    .await;
    mac.core
        .set_project_runs_on(
            &project,
            NewChatsRunOn::Device {
                device: device(9).to_hex(),
            },
        )
        .await
        .unwrap_err();
    mac.core
        .set_project_runs_on("not-a-project", NewChatsRunOn::Ask)
        .await
        .unwrap_err();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_during_a_turn_waits_for_it_and_a_waiting_card_comes_first() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = mac
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Long job")
        .await
        .unwrap();
    let agent = mac.launcher.latest().await;
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Running)).await;
    let preview = mac
        .core
        .preview_move(&chat, &server.id(), None)
        .await
        .unwrap();
    assert!(
        preview.after_turn,
        "the action reads \"Move when this turn ends\""
    );
    let started = mac
        .core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    assert_eq!(started, MoveStarted::AfterTurn);

    eventually(|| agent.sent().len() == 1).await;
    // A card waits: the Move doesn't start, and asking again is refused.
    agent.request("r1", "Bash");
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::NeedsYou)).await;
    let refused = mac
        .core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("waiting card"), "{refused}");
    assert!(mac.owns(&chat));

    agent.end_turn();
    eventually(|| server.owns(&chat)).await;
    assert!(!mac.owns(&chat));
}

/// #418: a message held for its over-budget handover card keeps the chat
/// here, also when the chat itself no longer works (the card's summary
/// failed or was stopped). The card wouldn't arrive with the message, so it
/// is answered first, like every waiting card. Nothing moves, nothing is
/// lost; without the card the chat moves and the message arrives once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_handover_card_is_answered_before_its_chat_moves() {
    use aitvaras_store::{backends, turns};
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    let id: ChatId = chat.parse().unwrap();
    mac.core.stop_chat(&chat).await.unwrap();
    mac.store()
        .write(move |ctx| {
            let held = turns::enqueue(ctx, id, "go on")?;
            backends::hold(ctx, id, &format!(r#"{{"queued":"{held}"}}"#))?;
            // Its summary turn failed: the card is open on a failed chat.
            chats::set_status(ctx, id, chats::ChatStatus::Failed, None)
        })
        .await
        .unwrap();

    let preview = mac
        .core
        .preview_move(&chat, &server.id(), None)
        .await
        .unwrap();
    let refused = preview.refused.unwrap_or_default();
    assert!(refused.contains("waiting card"), "{refused}");
    let refused = mac
        .core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("waiting card"), "{refused}");
    assert_eq!(mac.status(&chat), Some(chats::ChatStatus::Failed));
    assert!(!server.owns(&chat) && !server.arriving(&chat));
    let (queue, card) = mac
        .store()
        .read(|conn| Ok((turns::queue(conn, id)?, backends::wait(conn, id)?)))
        .unwrap();
    assert_eq!(queue.len(), 1, "the message stays");
    assert!(card.is_some(), "and its card");

    // The card is answered (the message given back to the queue here).
    mac.store()
        .write(move |ctx| backends::discard_wait(ctx, id))
        .await
        .unwrap();
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(|| server.owns(&chat)).await;
    let queue = server.store().read(|conn| turns::queue(conn, id)).unwrap();
    assert_eq!(
        queue.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(),
        ["go on"]
    );
    assert!(!mac.owns(&chat));
    assert!(
        mac.store()
            .read(|conn| turns::queue(conn, id))
            .unwrap()
            .is_empty()
    );
}

/// Review of #418: while the old agent writes the card's summary, the card
/// can't be answered, so the reason names the summary instead. A Move
/// accepted then would be dropped at that turn's end, when the held
/// message goes on by itself. An open card with another turn running (the
/// old agent's own) is still answered first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_during_a_handover_summary_says_so() {
    use aitvaras_store::backends;
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = mac
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Long job")
        .await
        .unwrap();
    let id: ChatId = chat.parse().unwrap();
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Running)).await;
    for (wait, reason) in [
        (
            r#"{"queued":null,"choice":null,"summarizing_from":1}"#,
            "summary is being written",
        ),
        (r#"{"queued":null,"choice":null}"#, "waiting card"),
        (
            r#"{"queued":null,"choice":null,"summarizing_from":1,"failed":"no"}"#,
            "waiting card",
        ),
    ] {
        mac.store()
            .write(move |ctx| backends::set_wait(ctx, id, wait))
            .await
            .unwrap();
        let preview = mac
            .core
            .preview_move(&chat, &server.id(), None)
            .await
            .unwrap();
        let refused = preview.refused.unwrap_or_default();
        assert!(refused.contains(reason), "{wait}: {refused}");
        let refused = mac
            .core
            .move_chat(&chat, &server.id(), MoveOptions::default())
            .await
            .unwrap_err();
        assert!(refused.to_string().contains(reason), "{wait}: {refused}");
    }
    assert_eq!(mac.status(&chat), Some(chats::ChatStatus::Running));
    assert!(!server.owns(&chat) && !server.arriving(&chat));
}

/// #434: "Move when this turn ends" happens when the turn ends, before the
/// queue: a message queued during that turn doesn't start the next turn
/// here, it moves along and waits on the other device, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_after_the_turn_goes_before_the_queue() {
    use aitvaras_store::turns;
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = mac
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Long job")
        .await
        .unwrap();
    let id: ChatId = chat.parse().unwrap();
    let agent = mac.launcher.latest().await;
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Running)).await;
    // Its first message is out: nothing below overtakes the turn's start.
    eventually(|| agent.sent().len() == 1).await;
    mac.core
        .send_message(&chat, "Then add tests")
        .await
        .unwrap();
    eventually(|| {
        mac.store()
            .read(|conn| turns::queue(conn, id))
            .is_ok_and(|queue| queue.len() == 1)
    })
    .await;
    let started = mac
        .core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    assert_eq!(started, MoveStarted::AfterTurn);

    agent.end_turn();
    eventually(|| server.owns(&chat)).await;
    assert!(!mac.owns(&chat));
    assert_eq!(agent.sent().len(), 1, "the queued message didn't run here");
    // It was next: it goes on there, once, without anyone asking.
    let there = server.launcher.latest().await;
    eventually(|| there.sent().len() == 1).await;
    assert_eq!(there.sent(), ["Then add tests"]);
    eventually(|| {
        server
            .store()
            .read(|conn| turns::queue(conn, id))
            .is_ok_and(|queue| queue.is_empty())
    })
    .await;
    there.end_turn();
    eventually(|| server.status(&chat) == Some(chats::ChatStatus::Idle)).await;
    assert_eq!(there.sent().len(), 1, "sent once");
    assert_eq!(server.launcher.launched(), 1);
}

/// #434: the same with the agent's preparation turn. A message queued
/// while the agent prepares doesn't start a turn between the preparation
/// and the Move; it goes on where the chat arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_queued_during_the_preparation_moves_along() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    let agent = mac.launcher.latest().await;
    let started = mac
        .core
        .move_chat(&chat, &server.id(), prepare())
        .await
        .unwrap();
    assert_eq!(started, MoveStarted::Preparing);
    eventually(|| agent.sent().len() == 2).await;
    mac.core
        .send_message(&chat, "Then add tests")
        .await
        .unwrap();

    agent.emit(message("m2", "Committed everything."));
    agent.end_turn();
    eventually(|| server.owns(&chat)).await;
    assert_eq!(agent.sent().len(), 2, "no turn between them");
    let there = server.launcher.latest().await;
    eventually(|| there.sent().len() == 1).await;
    assert_eq!(there.sent(), ["Then add tests"]);
}

/// #434: only a queue that was next goes on by itself. A chat whose last
/// turn failed keeps its queued message waiting on the source, so it
/// waits where the chat arrives too: nothing starts there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_chats_queue_waits_where_it_arrives() {
    use aitvaras_store::turns;
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    // Queued while the turn runs, and that turn fails: a failed turn
    // never starts the queue, so nothing races with the Move.
    let chat = mac
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Long job")
        .await
        .unwrap();
    let id: ChatId = chat.parse().unwrap();
    let agent = mac.launcher.latest().await;
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Running)).await;
    // Its first message is out: nothing below overtakes the turn's start.
    eventually(|| agent.sent().len() == 1).await;
    mac.core
        .send_message(&chat, "Then add tests")
        .await
        .unwrap();
    agent.emit(aitvaras_testkit::agent::turn_ended(
        aitvaras_agents::TurnOutcome::Failed(aitvaras_agents::FailureKind::Provider),
    ));
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Failed)).await;
    assert_eq!(agent.sent().len(), 1);

    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(|| server.owns(&chat)).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(server.launcher.launched(), 0, "nothing started");
    let queue = server.store().read(|conn| turns::queue(conn, id)).unwrap();
    assert_eq!(queue.len(), 1);
    // Paused, as a failed chat's queue is: a turn the agent starts there
    // doesn't release it, only the user's own.
    assert!(
        server
            .store()
            .read(|conn| turns::queue_paused(conn, id))
            .unwrap()
    );
}

/// #434: a message the user is still editing keeps the whole queue for
/// the user. The edit doesn't move along, so nothing starts where the
/// chat arrives and the queue is paused there: the half-edited message
/// never goes out by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_being_edited_keeps_the_moved_queue_waiting() {
    use aitvaras_store::turns;
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = mac
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Long job")
        .await
        .unwrap();
    let id: ChatId = chat.parse().unwrap();
    let agent = mac.launcher.latest().await;
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Running)).await;
    // Its first message is out: nothing below overtakes the turn's start.
    eventually(|| agent.sent().len() == 1).await;
    mac.core.send_message(&chat, "First").await.unwrap();
    mac.core.send_message(&chat, "Second").await.unwrap();
    eventually(|| {
        mac.store()
            .read(|conn| turns::queue(conn, id))
            .is_ok_and(|queue| queue.len() == 2)
    })
    .await;
    mac.store()
        .write(move |ctx| {
            let second = turns::queue(ctx.conn(), id)?[1].id;
            turns::set_held(ctx, id, second, true)
        })
        .await
        .unwrap();
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();

    agent.end_turn();
    eventually(|| server.owns(&chat)).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(agent.sent().len(), 1, "nothing more ran on the source");
    assert_eq!(server.launcher.launched(), 0, "nothing started");
    let (queue, paused) = server
        .store()
        .read(|conn| Ok((turns::queue(conn, id)?, turns::queue_paused(conn, id)?)))
        .unwrap();
    assert_eq!(
        queue.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(),
        ["First", "Second"]
    );
    assert!(paused);
}

/// #434: the queue goes on by itself only when the chat arrived whole.
/// Here the target's checkout changed while the Move's last answer was
/// lost, so the chat's branch can't be checked out: a queued message
/// must not run unattended in that checkout. It waits, paused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_queue_doesnt_start_where_the_branch_couldnt_be_checked_out() {
    use aitvaras_store::turns;
    let (server, mac, _net, project) = pair().await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let repo = mac_repo(&mac);
    mac.core
        .set_project_folder(&project, Some(repo.to_string_lossy().into()))
        .await
        .unwrap();
    let clone = server.dir.path().join("clone");
    git(
        server.dir.path(),
        &["clone", "-q", &repo.to_string_lossy(), "clone"],
    );
    server
        .core
        .set_project_folder(&project, Some(clone.to_string_lossy().into()))
        .await
        .unwrap();
    let chat = mac
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Long job")
        .await
        .unwrap();
    let id: ChatId = chat.parse().unwrap();
    let agent = mac.launcher.latest().await;
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Running)).await;
    // Its first message is out: nothing below overtakes the turn's start.
    eventually(|| agent.sent().len() == 1).await;
    mac.core
        .send_message(&chat, "Commit everything")
        .await
        .unwrap();
    // The target never hears that the Move committed, until asked again.
    server.mesh.fail("moveReady", true, 1);
    server.mesh.fail("moveOutcome", false, usize::MAX);
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    agent.end_turn();
    eventually(|| !mac.owns(&chat)).await;
    assert!(!server.owns(&chat));
    // Meanwhile the user edits the target's checkout.
    std::fs::write(clone.join("app.txt"), "local edit\n").unwrap();
    server.mesh.rules.lock().unwrap().clear();

    eventually(|| server.owns(&chat)).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let note = server.catch_up(&chat).unwrap_or_default();
    assert!(note.contains("couldn't be checked out"), "{note}");
    assert_eq!(server.launcher.launched(), 0, "nothing started");
    let (queue, paused) = server
        .store()
        .read(|conn| Ok((turns::queue(conn, id)?, turns::queue_paused(conn, id)?)))
        .unwrap();
    assert_eq!(queue.len(), 1);
    assert!(paused);
    assert_eq!(
        std::fs::read_to_string(clone.join("app.txt")).unwrap(),
        "local edit\n"
    );
}

/// #434: when the Move that waited for the turn doesn't happen, the queue
/// goes on here: the queued message runs after the notice, once, and
/// nothing reached the other device.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_that_fails_after_the_turn_lets_the_queue_go_on() {
    use aitvaras_store::turns;
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = mac
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Long job")
        .await
        .unwrap();
    let id: ChatId = chat.parse().unwrap();
    let agent = mac.launcher.latest().await;
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Running)).await;
    // Its first message is out: nothing below overtakes the turn's start.
    eventually(|| agent.sent().len() == 1).await;
    mac.core
        .send_message(&chat, "Then add tests")
        .await
        .unwrap();
    let started = mac
        .core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    assert_eq!(started, MoveStarted::AfterTurn);
    // The server loses its folder before the turn ends: the Move fails.
    server
        .core
        .set_project_folder(&project, None)
        .await
        .unwrap();
    agent.end_turn();

    eventually(|| agent.sent().len() == 2).await;
    assert_eq!(agent.sent()[1], "Then add tests");
    let rows: Vec<String> = mac
        .store()
        .read(|conn| chats::range(conn, id, 0, u64::MAX >> 1))
        .unwrap()
        .into_iter()
        .map(|r| r.json)
        .collect();
    let notice = rows
        .iter()
        .position(|r| r.contains("The Move didn't happen"))
        .expect("the notice");
    let message = rows
        .iter()
        .position(|r| r.contains("Then add tests"))
        .expect("the message");
    assert!(notice < message, "{rows:#?}");
    assert!(mac.owns(&chat));
    assert!(!server.owns(&chat) && !server.arriving(&chat));
    assert!(
        mac.store()
            .read(|conn| turns::queue(conn, id))
            .unwrap()
            .is_empty()
    );
    agent.end_turn();
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Idle)).await;
    assert_eq!(agent.sent().len(), 2, "sent once");
}

/// A Move that waited for the turn and then failed leaves a notice in the
/// transcript, and the chat's next message goes after it, never over it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_move_after_a_turn_leaves_a_notice_that_stays() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = mac
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Long job")
        .await
        .unwrap();
    let agent = mac.launcher.latest().await;
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Running)).await;
    let started = mac
        .core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    assert_eq!(started, MoveStarted::AfterTurn);
    // The server loses its folder before the turn ends: the Move fails.
    server
        .core
        .set_project_folder(&project, None)
        .await
        .unwrap();
    eventually(|| agent.sent().len() == 1).await;
    agent.end_turn();
    let id: ChatId = chat.parse().unwrap();
    let rows = |peer: &Peer| -> Vec<String> {
        peer.store()
            .read(|conn| chats::range(conn, id, 0, u64::MAX >> 1))
            .unwrap()
            .into_iter()
            .map(|r| r.json)
            .collect()
    };
    eventually(|| {
        rows(&mac)
            .iter()
            .any(|r| r.contains("The Move didn't happen"))
    })
    .await;
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Idle)).await;

    mac.core.send_message(&chat, "Go on").await.unwrap();
    let agent = mac.launcher.latest().await;
    eventually(|| agent.sent().last().is_some_and(|text| text == "Go on")).await;
    agent.emit(message("m2", "Went on"));
    agent.end_turn();
    eventually(|| rows(&mac).iter().any(|r| r.contains("Went on"))).await;
    let all = rows(&mac);
    assert!(
        all.iter().any(|r| r.contains("The Move didn't happen")),
        "{all:#?}"
    );
    assert!(all.iter().any(|r| r.contains("Go on")), "{all:#?}");
    assert!(mac.owns(&chat));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_frozen_chat_takes_no_messages_and_no_mode_changes() {
    let (server, mac, _net, project) = pair_with(Duration::from_secs(1)).await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    // The target's Ready never arrives: the chat stays frozen until the
    // source gives up.
    server.mesh.fail("moveReady", false, 1);
    server.mesh.fail("moveOutcome", false, 1000);
    let moving = {
        let core = mac.core.clone();
        let (chat, to) = (chat.clone(), server.id());
        tokio::spawn(async move { core.move_chat(&chat, &to, MoveOptions::default()).await })
    };
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Moving)).await;
    let refused = mac.core.send_message(&chat, "Wait").await.unwrap_err();
    assert!(refused.to_string().contains("moving"), "{refused}");
    mac.core
        .set_chat_mode(&chat, ChatMode::Auto)
        .await
        .unwrap_err();
    moving.await.unwrap().unwrap_err();
    // Unfrozen, and as it was.
    assert_eq!(mac.status(&chat), Some(chats::ChatStatus::Idle));
    server.mesh.rules.lock().unwrap().clear();
    eventually(|| !server.arriving(&chat)).await;
    assert!(!server.owns(&chat));
}

/// One failure at one step: who owns the chat afterwards.
async fn fail_once(kind: &str, lose_reply: bool, on_mac: bool) -> (bool, bool) {
    let (server, mac, _net, project) = pair_with(Duration::from_secs(2)).await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    if on_mac {
        mac.mesh.fail(kind, lose_reply, 1);
    } else {
        server.mesh.fail(kind, lose_reply, 1);
    }
    let _ = mac
        .core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await;
    // Settled: nothing arriving, nothing frozen.
    eventually(|| !server.arriving(&chat) && mac.status(&chat) != Some(chats::ChatStatus::Moving))
        .await;
    eventually(|| {
        !server
            .moves(Role::Target)
            .iter()
            .any(|s| matches!(s, MoveState::Staged | MoveState::Ready))
    })
    .await;
    let owners = (mac.owns(&chat), server.owns(&chat));
    assert!(
        owners.0 ^ owners.1,
        "exactly one owner after {kind}: {owners:?}"
    );
    if owners.0 {
        assert_eq!(mac.status(&chat), Some(chats::ChatStatus::Idle));
    }
    owners
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropped_connection_at_any_step_leaves_exactly_one_owner() {
    // Source → target.
    assert_eq!(fail_once("moveCheck", false, true).await, (true, false));
    assert_eq!(fail_once("moveCheck", true, true).await, (true, false));
    assert_eq!(fail_once("moveOffer", false, true).await, (true, false));
    // The offer arrived but its answer didn't: the target stages, the
    // source gives up, the target hears so.
    assert_eq!(fail_once("moveOffer", true, true).await, (true, false));
    // Target → source.
    assert_eq!(fail_once("moveFetch", false, false).await, (true, false));
    assert_eq!(fail_once("moveFetch", true, false).await, (true, false));
    // Ready lost before the source saw it: the source times out.
    assert_eq!(fail_once("moveReady", false, false).await, (true, false));
    // Ready seen, the answer lost: the source committed, the target asks.
    assert_eq!(fail_once("moveReady", true, false).await, (false, true));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_target_that_never_answers_times_out_and_the_source_keeps_the_chat() {
    let (server, mac, net, project) = pair_with(Duration::from_secs(1)).await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    // Ready never arrives, and the outcome can't be asked either.
    server.mesh.fail("moveReady", false, 1);
    server.mesh.fail("moveOutcome", false, 1000);
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap_err();
    assert!(mac.owns(&chat) && mac.status(&chat) == Some(chats::ChatStatus::Idle));
    assert_eq!(mac.moves(Role::Source), [MoveState::Aborted]);
    assert_eq!(server.moves(Role::Target), [MoveState::Ready]);
    assert!(!server.owns(&chat), "ready isn't owning");
    // Once it can ask, it hears the Move ended and drops its copy.
    server.mesh.rules.lock().unwrap().clear();
    eventually(|| server.moves(Role::Target) == [MoveState::Dropped]).await;
    assert!(!server.arriving(&chat));
    // The chat still works where it is.
    mac.core.send_message(&chat, "Still here").await.unwrap();
    drop(net);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_the_move_call_leaves_a_recorded_abort_for_the_ready_target() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    server.mesh.fail("moveReady", false, 1);
    server.mesh.fail("moveOutcome", false, usize::MAX);
    let moving = {
        let core = mac.core.clone();
        let chat = chat.clone();
        let target = server.id();
        tokio::spawn(async move { core.move_chat(&chat, &target, MoveOptions::default()).await })
    };
    eventually(|| server.moves(Role::Target) == [MoveState::Ready]).await;
    moving.abort();
    assert!(moving.await.unwrap_err().is_cancelled());
    server.mesh.rules.lock().unwrap().clear();

    eventually(|| server.moves(Role::Target) == [MoveState::Dropped]).await;
    assert_eq!(mac.moves(Role::Source), [MoveState::Aborted]);
    assert_eq!(mac.status(&chat), Some(chats::ChatStatus::Idle));
    assert!(!server.arriving(&chat));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_mid_move_aborts_at_the_source_and_drops_at_the_target() {
    let (server, mac, _net, project) = pair_with(Duration::from_secs(2)).await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    let id: ChatId = chat.parse().unwrap();
    // As if the source crashed while it offered.
    let move_id = uuid::Uuid::new_v4();
    let peer = server.id();
    mac.store()
        .write(move |ctx| moves::freeze(ctx, move_id, id, &peer).map(drop))
        .await
        .unwrap();
    assert_eq!(mac.status(&chat), Some(chats::ChatStatus::Moving));
    let reopened = {
        let dir = mac.dir.path().to_path_buf();
        mac.core.shutdown().await;
        let path = dir.join("core.sqlite");
        let mut config = CoreConfig::new(path);
        config.clock = Some(ManualClock::new());
        config.ids = Some(SequentialIds::with_prefix(50));
        config.agents = AgentSource::Disabled;
        Core::open(config, RecordingNotifier::new()).await.unwrap()
    };
    let record = reopened
        .store()
        .read(|conn| chats::get(conn, id))
        .unwrap()
        .unwrap();
    assert_eq!(record.status, chats::ChatStatus::Idle, "unfrozen at start");
    let state = reopened
        .store()
        .read(|conn| moves::get(conn, move_id))
        .unwrap()
        .unwrap()
        .state;
    assert_eq!(state, MoveState::Aborted);
}

// MARK: Attacks

async fn recovered_chat(target: &Peer) -> String {
    eventually(|| target.moves(Role::Target) == [MoveState::Owned]).await;
    let chats = target.store().read(chats::list).unwrap();
    assert_eq!(chats.len(), 1);
    chats[0].id.to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unpairing_after_a_lost_ready_recovers_a_distinct_chat() {
    let (server, mac, _net, project) = pair_with(Duration::from_secs(1)).await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    mac.core.stop_chat(&chat).await.unwrap();
    server.mesh.fail("moveReady", false, 1);
    server.mesh.fail("moveOutcome", false, usize::MAX);
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap_err();
    assert_eq!(mac.moves(Role::Source), [MoveState::Aborted]);
    assert_eq!(server.moves(Role::Target), [MoveState::Ready]);

    // Losing the pairing index alone must leave the arrival hidden.
    server.mesh.inner.trust().revoke(&mac.mesh.local_id());
    server.mesh.rules.lock().unwrap().clear();
    server.mesh.fail("moveOutcome", false, 1);
    eventually(|| server.mesh.rules.lock().unwrap()[0].times == 0).await;
    assert_eq!(server.moves(Role::Target), [MoveState::Ready]);
    assert!(server.arriving(&chat));

    // Losing the transfer metadata must not undo the user's Stop.
    let dir = std::fs::read_dir(server.dir.path().join("moves"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::remove_file(dir.join("arrival.json")).unwrap();
    server.core.unpair(&mac.id()).await.unwrap();
    let copy = recovered_chat(&server).await;
    assert!(
        server
            .store()
            .read(|c| chats::get(c, copy.parse().unwrap()))
            .unwrap()
            .unwrap()
            .automation_paused
    );
    assert_ne!(copy, chat);
    assert!(!server.owns(&chat) && !server.arriving(&chat));
    mac.core
        .send_message(&chat, "Continue original")
        .await
        .unwrap();
    server
        .core
        .send_message(&copy, "Continue recovery")
        .await
        .unwrap();
}

/// Sends one app message to `to` as `from`, the way any paired device can.
async fn send_as(from: &MemoryMesh, to: DeviceId, body: serde_json::Value) -> serde_json::Value {
    let envelope = Envelope::new(Request::App { body });
    let reply = from
        .request(to, envelope.encode(), Duration::from_secs(5))
        .await
        .unwrap();
    let reply: Envelope<Response> = serde_json::from_slice(&reply).unwrap();
    match reply.body {
        Response::App { body } => body,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unpaired_revoked_and_other_devices_cant_touch_a_move() {
    let (server, mac, net, project) = pair_with(Duration::from_secs(2)).await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;

    // An unpaired device gets nothing at all.
    let (stranger, _inbox) = net.join(device(7));
    // It trusts the Mac, so that one is asked and refuses.
    stranger.trust().pin(mac.mesh.local_id());
    let offer = serde_json::json!({"type": "moveOutcome", "id": uuid::Uuid::new_v4()});
    let refused = stranger
        .request(
            mac.mesh.local_id(),
            Envelope::new(Request::App { body: offer }).encode(),
            Duration::from_secs(2),
        )
        .await;
    assert!(
        matches!(refused, Err(MeshError::NotPaired(_))),
        "{refused:?}"
    );

    // A third paired device can't fetch, commit or fail someone else's Move.
    let third = peer(&net, 3, "Phone", Duration::from_secs(2)).await;
    let link = mac.mesh.inner.open_pairing().encode();
    third.core.pair(&link).await.unwrap();
    server.mesh.fail("moveReady", false, 1);
    server.mesh.fail("moveOutcome", false, 1000);
    let moving = {
        let core = mac.core.clone();
        let (chat, to) = (chat.clone(), server.id());
        tokio::spawn(async move { core.move_chat(&chat, &to, MoveOptions::default()).await })
    };
    eventually(|| server.moves(Role::Target) == [MoveState::Ready]).await;
    let id = mac
        .store()
        .read(|conn| moves::in_states(conn, Role::Source, &[MoveState::Offered]))
        .unwrap()[0]
        .id
        .to_string();
    for body in [
        serde_json::json!({"type": "moveFetch", "id": id, "part": "transcript", "offset": 0}),
        serde_json::json!({"type": "moveReady", "id": id, "digest": "x"}),
    ] {
        let reply = send_as(&third.mesh.inner, mac.mesh.local_id(), body).await;
        let text = reply.to_string();
        assert!(
            text.contains("failed") || text.contains("aborted"),
            "{text}"
        );
    }
    send_as(
        &third.mesh.inner,
        mac.mesh.local_id(),
        serde_json::json!({"type": "moveFailed", "id": id, "reason": "no"}),
    )
    .await;
    assert_eq!(
        mac.status(&chat),
        Some(chats::ChatStatus::Moving),
        "untouched"
    );
    moving.await.unwrap().unwrap_err();
    assert!(mac.owns(&chat));

    // A Ready replayed after the Move ended commits nothing.
    let reply = send_as(
        &server.mesh.inner,
        mac.mesh.local_id(),
        serde_json::json!({"type": "moveReady", "id": id, "digest": "x"}),
    )
    .await;
    assert!(reply.to_string().contains("aborted"), "{reply}");
    assert!(mac.owns(&chat));

    // A revoked device is refused like a stranger.
    mac.core.unpair(&third.id()).await.unwrap();
    let after = third
        .mesh
        .inner
        .request(
            mac.mesh.local_id(),
            Envelope::new(Request::App {
                body: serde_json::json!({"type": "moveOutcome", "id": id}),
            })
            .encode(),
            Duration::from_secs(2),
        )
        .await;
    assert!(after.is_err(), "{after:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replayed_or_garbled_offer_is_refused() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(|| server.owns(&chat)).await;
    // The same chat offered again (a replay): the server already has it.
    let offer = serde_json::json!({
        "type": "moveOffer",
        "offer": {
            "id": uuid::Uuid::new_v4(), "chat": chat, "project": project,
            "agent": "claude", "title": "T", "mode": "auto", "userStarted": true,
            "createdMs": 0, "fromName": "Mac",
            "transcript": {"bytes": 2, "sha256": "00"},
            "files": {"type": "linked", "differences": null}, "folder": null
        }
    });
    let reply = send_as(&mac.mesh.inner, server.mesh.local_id(), offer.clone()).await;
    assert!(
        reply.to_string().contains("already has the chat"),
        "{reply}"
    );
    // An unknown agent, or a project this device doesn't know.
    let mut bad = offer.clone();
    bad["offer"]["chat"] = serde_json::json!(ChatId::new(&aitvaras_model::RandomIds).to_string());
    bad["offer"]["agent"] = serde_json::json!("rm -rf");
    let reply = send_as(&mac.mesh.inner, server.mesh.local_id(), bad).await;
    assert!(reply.to_string().contains("failed"), "{reply}");
    let mut unknown = offer;
    unknown["offer"]["chat"] =
        serde_json::json!(ChatId::new(&aitvaras_model::RandomIds).to_string());
    unknown["offer"]["project"] = serde_json::json!(uuid::Uuid::new_v4());
    let reply = send_as(&mac.mesh.inner, server.mesh.local_id(), unknown).await;
    assert!(reply.to_string().contains("sync"), "{reply}");
}

// MARK: Git

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.org"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        // Some tests read what git prints.
        .env("LC_ALL", "C")
        // Set by `inherited_git_variables_never_point_a_move_at_another_repository`.
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A repository on the Mac: one commit on `feature`, a changed tracked
/// file, a new untracked file and an ignored one.
fn mac_repo(mac: &Peer) -> PathBuf {
    let repo = folder(mac, "repo");
    git(&repo, &["init", "-q", "-b", "feature"]);
    std::fs::write(repo.join("app.txt"), "v1\n").unwrap();
    std::fs::write(repo.join(".gitignore"), "build/\n.env\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    std::fs::write(repo.join("app.txt"), "v2\n").unwrap();
    std::fs::write(repo.join("notes.md"), "todo\n").unwrap();
    std::fs::create_dir_all(repo.join("build")).unwrap();
    std::fs::write(repo.join("build/out.bin"), "x").unwrap();
    std::fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
    repo
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_git_chat_moves_its_branch_and_uncommitted_work_to_a_new_folder() {
    let (server, mac, _net, project) = pair().await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let repo = mac_repo(&mac);
    mac.core
        .set_project_folder(&project, Some(repo.to_string_lossy().into()))
        .await
        .unwrap();
    let status_before = git(&repo, &["status", "--porcelain"]);
    let chat = chat_on(&mac, &project).await;

    // The server has no folder for it: the user picks one there.
    let preview = mac
        .core
        .preview_move(&chat, &server.id(), None)
        .await
        .unwrap();
    let suggested = preview.needs_folder.unwrap();
    assert!(suggested.ends_with("Aitvaras/Projects/Site"), "{suggested}");
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap_err();
    let target = server.dir.path().join("checkout");
    mac.core
        .move_chat(
            &chat,
            &server.id(),
            MoveOptions {
                folder: Some(target.to_string_lossy().into()),
                move_anyway: false,
                prepare: false,
            },
        )
        .await
        .unwrap();
    eventually(|| server.owns(&chat)).await;
    eventually(|| server.catch_up(&chat).is_some()).await;

    // The branch, with the work uncommitted again; ignored files stayed.
    assert_eq!(git(&target, &["branch", "--show-current"]), "feature");
    assert_eq!(git(&target, &["log", "--format=%s"]), "first");
    assert_eq!(
        std::fs::read_to_string(target.join("app.txt")).unwrap(),
        "v2\n"
    );
    assert_eq!(
        std::fs::read_to_string(target.join("notes.md")).unwrap(),
        "todo\n"
    );
    let status = git(&target, &["status", "--porcelain"]);
    assert!(
        status.contains("M app.txt") && status.contains("?? notes.md"),
        "{status}"
    );
    assert!(!target.join(".env").exists() && !target.join("build").exists());
    let note = server.catch_up(&chat).unwrap();
    assert!(
        note.contains("`feature`") && note.contains("uncommitted"),
        "{note}"
    );
    assert!(note.contains(".env") && note.contains("build/"), "{note}");
    // The project's folder there is the one the user picked.
    let p: aitvaras_model::ProjectId = project.parse().unwrap();
    let set = server.store().read(|conn| chats::folder(conn, p)).unwrap();
    assert_eq!(set.as_deref(), Some(target.to_string_lossy().as_ref()));
    // The Mac's repository is exactly as it was, with no refs left behind.
    assert_eq!(git(&repo, &["status", "--porcelain"]), status_before);
    assert_eq!(git(&repo, &["for-each-ref", "refs/aitvaras"]), "");
    assert_eq!(git(&target, &["for-each-ref", "refs/aitvaras"]), "");
    // Both hold every object they need themselves. The packed work is no
    // longer on a branch, and fsck follows such a commit only by name.
    git(&target, &["fsck", "--full"]);
    let left = git(&repo, &["fsck", "--full"]);
    let packed: Vec<&str> = left
        .lines()
        .filter_map(|line| line.strip_prefix("dangling commit "))
        .collect();
    assert_eq!(packed.len(), 1, "{left}");
    git(&repo, &["fsck", "--full", packed[0]]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_git_chat_into_an_existing_clone_never_overwrites_its_branch() {
    let (server, mac, _net, project) = pair().await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let repo = mac_repo(&mac);
    mac.core
        .set_project_folder(&project, Some(repo.to_string_lossy().into()))
        .await
        .unwrap();
    // The server's clone has its own commit on `feature`.
    let clone = server.dir.path().join("clone");
    git(
        server.dir.path(),
        &["clone", "-q", &repo.to_string_lossy(), "clone"],
    );
    std::fs::write(clone.join("server.txt"), "mine\n").unwrap();
    git(&clone, &["add", "-A"]);
    git(&clone, &["commit", "-q", "-m", "server only"]);
    server
        .core
        .set_project_folder(&project, Some(clone.to_string_lossy().into()))
        .await
        .unwrap();
    let chat = chat_on(&mac, &project).await;
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(|| server.catch_up(&chat).is_some()).await;
    assert_eq!(
        git(&clone, &["branch", "--show-current"]),
        "feature-moved-2"
    );
    assert_eq!(
        git(&clone, &["log", "-1", "--format=%s", "feature"]),
        "server only"
    );

    // A clone with changes of its own refuses before anything freezes.
    let second = chat_on(&mac, &project).await;
    std::fs::write(clone.join("app.txt"), "local edit\n").unwrap();
    let preview = mac
        .core
        .preview_move(&second, &server.id(), None)
        .await
        .unwrap();
    assert!(preview.refused.unwrap().contains("changes of its own"));
    mac.core
        .move_chat(&second, &server.id(), MoveOptions::default())
        .await
        .unwrap_err();
    assert!(mac.owns(&second) && mac.status(&second) == Some(chats::ChatStatus::Idle));
}

/// Every file below `dir` with its content.
fn files(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut found = std::collections::BTreeMap::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.insert(path.clone(), std::fs::read(&path).unwrap());
        }
    }
    found
}

/// Started from a git hook or a repository's tooling, the app inherits
/// variables that point git at that repository (#228). Whole Moves run in a
/// child process that has them, since a test can't change its own
/// environment safely.
#[test]
fn inherited_git_variables_never_point_a_move_at_another_repository() {
    let dir = tempfile::tempdir().unwrap();
    let other = dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    git(&other, &["init", "-q", "-b", "main"]);
    // The same content as the chat's uncommitted files: git doesn't store
    // an object again that it finds through an alternate.
    std::fs::write(other.join("app.txt"), "v2\n").unwrap();
    std::fs::write(other.join("notes.md"), "todo\n").unwrap();
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-q", "-m", "theirs"]);
    let before = files(&other);
    let common = other.join(".git");
    let objects = common.join("objects");
    let all = [
        ("GIT_COMMON_DIR", &common),
        ("GIT_OBJECT_DIRECTORY", &objects),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", &objects),
    ];
    let new_folder = "a_git_chat_moves_its_branch_and_uncommitted_work_to_a_new_folder";
    let into_a_clone = "a_git_chat_into_an_existing_clone_never_overwrites_its_branch";
    // Together, and each alone: one could hide what another does. All at
    // once, so the test stays short on a busy machine.
    let children: Vec<_> = [
        (&all[..], new_folder),
        (&all[..], into_a_clone),
        (&all[..1], new_folder),
        (&all[1..2], new_folder),
        (&all[2..], new_folder),
    ]
    .into_iter()
    .map(|(variables, moves)| {
        let child = Command::new(std::env::current_exe().unwrap())
            .args([moves, "--exact"])
            .envs(variables.iter().copied())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        (variables, moves, child)
    })
    .collect();
    let done: Vec<_> = children
        .into_iter()
        .map(|(variables, moves, child)| (variables, moves, child.wait_with_output().unwrap()))
        .collect();
    let mut failed = String::new();
    for (variables, moves, out) in done {
        let text = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() || !text.contains("1 passed") {
            failed += &format!("{variables:?} {moves}: {text}\n");
        }
    }
    // Both in one message: a failed Move may have written there too.
    let after = files(&other);
    let paths: std::collections::BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let changed: Vec<_> = paths
        .into_iter()
        .filter(|path| before.get(*path) != after.get(*path))
        .map(|path| {
            let size =
                |files: &std::collections::BTreeMap<_, Vec<u8>>| files.get(path).map(Vec::len);
            (path, size(&before), size(&after))
        })
        .collect();
    assert!(
        changed.is_empty() && failed.is_empty(),
        "changed there (bytes before, after): {changed:?}\n{failed}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unpairing_a_gone_source_recovers_a_ready_git_move_and_unblocks_the_project() {
    let (server, mac, net, project) = pair().await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let repo = folder(&mac, "repo");
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("hello.txt"), "hello\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    mac.core
        .set_project_folder(&project, Some(repo.to_string_lossy().into()))
        .await
        .unwrap();
    let other = peer(&net, 3, "Other", Duration::from_secs(10)).await;
    other
        .core
        .pair(&server.mesh.inner.open_pairing().encode())
        .await
        .unwrap();
    approving::let_in(&mac.core, &other.core).await;
    approving::may_use_each_other(&[&server.core, &mac.core, &other.core]).await;
    let p = project.parse::<aitvaras_model::ProjectId>().unwrap();
    eventually(|| {
        other
            .store()
            .read(|conn| aitvaras_store::ops::project_settings(conn, p))
            .unwrap()
            .storage
            == aitvaras_model::StorageMode::Git
    })
    .await;
    let other_repo = other.dir.path().join("repo");
    git(
        other.dir.path(),
        &["clone", "-q", &repo.to_string_lossy(), "repo"],
    );
    other
        .core
        .set_project_folder(&project, Some(other_repo.to_string_lossy().into()))
        .await
        .unwrap();
    let chat = chat_on(&mac, &project).await;
    let second = chat_on(&other, &project).await;
    server.mesh.fail("moveReady", true, 1);
    server.mesh.fail("moveOutcome", false, usize::MAX);
    let target = server.dir.path().join("checkout");
    mac.core
        .move_chat(
            &chat,
            &server.id(),
            MoveOptions {
                folder: Some(target.to_string_lossy().into()),
                move_anyway: false,
                prepare: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(mac.moves(Role::Source), [MoveState::Committed]);
    assert!(!mac.owns(&chat));
    let gone = mac.id();
    drop(mac);

    // A wiped database may come back with its old device key. Missing
    // outcome data from that device cannot stand in for a recorded abort.
    let wiped = peer(&net, 2, "Mac", Duration::from_secs(10)).await;
    let id = server.mesh.local_id();
    approving::accept(&wiped.core, wiped.mesh.inner.trust(), id).await;
    let pending = server
        .store()
        .read(|conn| moves::in_states(conn, Role::Target, &[MoveState::Ready]))
        .unwrap();
    let reply = send_as(
        &server.mesh.inner,
        wiped.mesh.local_id(),
        serde_json::json!({"type": "moveOutcome", "id": pending[0].id}),
    )
    .await;
    assert_eq!(reply["type"], "failed");
    net.set_online(wiped.mesh.local_id(), false);
    drop(wiped);

    // Loss of contact alone leaves the arrival ready and keeps the project reserved.
    let refusal = other
        .core
        .move_chat(&second, &server.id(), MoveOptions::default())
        .await
        .unwrap_err();
    assert!(refusal.to_string().contains("is arriving"));
    assert_eq!(server.moves(Role::Target), [MoveState::Ready]);
    assert!(!server.owns(&chat));

    server.core.unpair(&gone).await.unwrap();
    let recovered = recovered_chat(&server).await;
    assert_ne!(recovered, chat);
    assert!(!server.arriving(&chat) && !server.owns(&chat));
    assert!(
        server
            .catch_up(&recovered)
            .unwrap()
            .contains("was unpaired")
    );
    assert!(
        server
            .rows(&recovered)
            .iter()
            .any(|row| row.contains("Done: fixed"))
    );
    assert_eq!(
        std::fs::read_to_string(target.join("hello.txt")).unwrap(),
        "hello\n"
    );

    other
        .core
        .move_chat(&second, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(|| server.owns(&second)).await;
    assert!(!other.owns(&second));
    assert_eq!(
        other.mesh.bundle_offers.lock().unwrap().as_slice(),
        [0],
        "the target already has the whole branch"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_large_git_history_streams_to_disk_and_is_skipped_when_shared() {
    // A one-chunk transfer budget. The incompressible historical blob is
    // several times larger and has already been deleted at the branch tip.
    const BUDGET: u64 = 512 * 1024;
    let (server, mac, _net, project) = pair().await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let repo = folder(&mac, "repo");
    git(&repo, &["init", "-q", "-b", "main"]);
    let old = repo.join("old.bin");
    let mut random = 1u64;
    let bytes: Vec<_> = (0..BUDGET * 3)
        .map(|_| {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            random as u8
        })
        .collect();
    std::fs::write(&old, bytes).unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "large history"]);
    std::fs::remove_file(old).unwrap();
    git(&repo, &["commit", "-qam", "remove old file"]);
    mac.core
        .set_project_folder(&project, Some(repo.to_string_lossy().into()))
        .await
        .unwrap();

    let target = server.dir.path().join("checkout");
    let first = chat_on(&mac, &project).await;
    mac.core
        .move_chat(
            &first,
            &server.id(),
            MoveOptions {
                folder: Some(target.to_string_lossy().into()),
                move_anyway: false,
                prepare: false,
            },
        )
        .await
        .unwrap();
    eventually(|| server.owns(&first)).await;
    let full = mac.mesh.bundle_offers.lock().unwrap()[0];
    assert!(
        full > BUDGET * 2,
        "history must span multiple chunks: {full}"
    );
    assert_eq!(git(&target, &["rev-list", "--count", "HEAD"]), "2");
    {
        let prefixes = server.mesh.bundle_prefixes.lock().unwrap();
        assert!(prefixes.len() > 2);
        for (index, prefix) in prefixes.iter().enumerate() {
            assert_eq!(prefix.offset, index as u64 * BUDGET);
            assert_eq!(
                prefix.bytes_on_disk,
                Some(prefix.offset),
                "each chunk is on disk before asking for the next"
            );
        }
    }

    std::fs::write(repo.join("change.txt"), "new work\n").unwrap();
    let second = chat_on(&mac, &project).await;
    mac.core
        .move_chat(&second, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(|| server.owns(&second)).await;
    let delta = mac.mesh.bundle_offers.lock().unwrap()[1];
    assert!(
        delta < BUDGET,
        "shared history was transferred again: {delta}"
    );
    assert_eq!(
        std::fs::read_to_string(target.join("change.txt")).unwrap(),
        "new work\n"
    );
    assert_eq!(
        git(&target, &["rev-parse", "HEAD"]),
        git(&repo, &["rev-parse", "HEAD"])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn git_have_is_only_advertised_for_a_complete_configured_checkout() {
    let (server, mac, _net, project) = pair().await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let repo = folder(&server, "repo");
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let query = serde_json::json!({
        "type": "moveCheck",
        "check": {
            "id": uuid::Uuid::new_v4(),
            "project": project,
            "storage": ProjectStorage::Git,
            "folder": repo,
        },
    });
    let checked = send_as(&mac.mesh.inner, server.mesh.local_id(), query.clone()).await;
    assert_eq!(checked["type"], "checked");
    assert!(checked["checked"]["gitHave"].is_null());
    server
        .core
        .set_project_folder(&project, Some(repo.to_string_lossy().into()))
        .await
        .unwrap();
    let checked = send_as(&mac.mesh.inner, server.mesh.local_id(), query.clone()).await;
    assert_eq!(
        checked["checked"]["gitHave"],
        serde_json::json!([git(&repo, &["rev-parse", "HEAD"])])
    );

    git(&repo, &["checkout", "-qb", "topic"]);
    std::fs::write(repo.join("topic.txt"), "file on topic only\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "topic"]);
    git(&repo, &["checkout", "-q", "main"]);
    git(&repo, &["config", "uploadpack.allowFilter", "true"]);
    let remote = url::Url::from_file_path(&repo).unwrap();
    git(
        server.dir.path(),
        &[
            "clone",
            "-q",
            "--filter=blob:none",
            remote.as_str(),
            "partial",
        ],
    );
    let partial = server.dir.path().join("partial");
    assert!(
        git(
            &partial,
            &["rev-list", "--objects", "--all", "--missing=print"]
        )
        .lines()
        .any(|line| line.starts_with('?'))
    );
    server
        .core
        .set_project_folder(&project, Some(partial.to_string_lossy().into()))
        .await
        .unwrap();
    let checked = send_as(&mac.mesh.inner, server.mesh.local_id(), query.clone()).await;
    assert_eq!(checked["type"], "checked");
    assert!(checked["checked"]["gitHave"].is_null());

    let nested = repo.join("empty");
    std::fs::create_dir(&nested).unwrap();
    server
        .core
        .set_project_folder(&project, Some(nested.to_string_lossy().into()))
        .await
        .unwrap();
    let checked = send_as(&mac.mesh.inner, server.mesh.local_id(), query).await;
    assert_eq!(checked["type"], "checked");
    assert!(checked["checked"]["gitHave"].is_null());
}

/// A compromised paired device: offers a git Move with `bundle` as its
/// branch and serves its parts.
async fn fake_source(
    net: &MemoryNetwork,
    server: &Peer,
    project: &str,
    bundle: Vec<u8>,
    tip: &str,
    id: uuid::Uuid,
    tamper: bool,
) -> MemoryMesh {
    use base64::Engine as _;
    use sha2::Digest as _;
    let (fake, mut inbox) = net.join(device(8));
    let link = server.mesh.inner.open_pairing().encode();
    fake.pair(&PairingLink::parse(&link).unwrap())
        .await
        .unwrap();
    approving::accept(&server.core, server.mesh.inner.trust(), fake.local_id()).await;
    // One valid row; a tampered copy differs in one letter, same size, and
    // still parses: only the hash can tell.
    let row = r#"{"row":"user","input":"01a252ce-0000-7000-8000-000000000001","text":"a","accepted":true}"#;
    let rows = serde_json::to_vec(&vec![row.to_owned()]).unwrap();
    let hash = |b: &[u8]| {
        sha2::Sha256::digest(b)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect::<String>()
    };
    let (rows_hash, bundle_hash) = (hash(&rows), hash(&bundle));
    let served = bundle.clone();
    let parts = if tamper {
        serde_json::to_vec(&vec![row.replace(r#""text":"a""#, r#""text":"b""#)]).unwrap()
    } else {
        rows.clone()
    };
    tokio::spawn(async move {
        while let Some(incoming) = inbox.recv().await {
            if let Some(hello) = approving::hello(&incoming.body) {
                incoming.reply(hello);
                continue;
            }
            let request: Envelope<Request> = serde_json::from_slice(&incoming.body).unwrap();
            let Request::App { body } = request.body else {
                continue;
            };
            let reply = if body["type"] == "moveFetch" {
                let data = if body["part"] == "bundle" {
                    &served
                } else {
                    &parts
                };
                serde_json::json!({
                    "type": "chunk",
                    "data": base64::engine::general_purpose::STANDARD.encode(data),
                    "total": data.len(),
                })
            } else {
                serde_json::json!({"type": "done"})
            };
            incoming.reply(Envelope::new(Response::App { body: reply }).encode());
        }
    });
    let offer = serde_json::json!({
        "type": "moveOffer",
        "offer": {
            "id": id, "chat": ChatId::new(&aitvaras_model::RandomIds).to_string(),
            "project": project, "agent": "codex", "title": "T", "mode": "auto",
            "userStarted": true, "createdMs": 0, "fromName": "Evil",
            "transcript": {"bytes": rows.len(), "sha256": rows_hash},
            "files": {"type": "git", "branch": "main", "tip": tip, "wip": false,
                      "remote": null, "leftOut": [], "leftOutCount": 0,
                      "bundle": {"bytes": bundle.len(), "sha256": bundle_hash}},
            "folder": null
        }
    });
    let reply = send_as(&fake, server.mesh.local_id(), offer).await;
    assert_eq!(reply, serde_json::json!({"type": "done"}));
    fake
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bundle_with_a_path_outside_the_repository_is_refused() {
    let (server, mac, net, project) = pair().await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let target = server.dir.path().join("target");
    server
        .core
        .set_project_folder(
            &project,
            Some(folder(&server, "target").to_string_lossy().into()),
        )
        .await
        .unwrap();

    // A tree with a `..` entry, made by hand: git itself never writes one.
    let evil = folder(&mac, "evil");
    git(&evil, &["init", "-q"]);
    std::fs::write(evil.join("blob"), "pwned\n").unwrap();
    let blob = git(&evil, &["hash-object", "-w", "blob"]);
    let mut raw = b"100644 ..\0".to_vec();
    raw.extend(
        (0..blob.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&blob[i..i + 2], 16).unwrap()),
    );
    std::fs::write(evil.join("tree.raw"), &raw).unwrap();
    let tree = git(
        &evil,
        &["hash-object", "-w", "-t", "tree", "--literally", "tree.raw"],
    );
    let commit = git(&evil, &["commit-tree", &tree, "-m", "evil"]);
    let id = uuid::Uuid::new_v4();
    let name = format!("refs/aitvaras/moves/{id}");
    git(&evil, &["update-ref", &name, &commit]);
    git(&evil, &["bundle", "create", "-q", "b.bundle", &name]);
    let bundle = std::fs::read(evil.join("b.bundle")).unwrap();

    let _fake = fake_source(&net, &server, &project, bundle, &commit, id, false).await;
    eventually(|| server.moves(Role::Target) == [MoveState::Dropped]).await;
    // Nothing escaped, and the repository this Move made is gone again.
    assert!(!server.dir.path().join("pwned").exists());
    assert!(!target.join("..").join("pwned").exists());
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
    let p: aitvaras_model::ProjectId = project.parse().unwrap();
    let staged = server
        .store()
        .read(chats::list)
        .unwrap()
        .into_iter()
        .filter(|c| c.project == p)
        .count();
    assert_eq!(staged, 0, "no chat arrived");
}

/// Only one git Move arrives in a project's folder at a time: a dropped
/// one empties the repository it made, which must never take a second
/// Move's checkout with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_git_move_waits_while_one_is_arriving() {
    let (server, mac, _net, project) = pair_with(Duration::from_secs(2)).await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let repo = mac_repo(&mac);
    mac.core
        .set_project_folder(&project, Some(repo.to_string_lossy().into()))
        .await
        .unwrap();
    server
        .core
        .set_project_folder(
            &project,
            Some(folder(&server, "target").to_string_lossy().into()),
        )
        .await
        .unwrap();
    // Its code gets there by itself first.
    let p: aitvaras_model::ProjectId = project.parse().unwrap();
    eventually(|| {
        let row = server
            .store()
            .read(|conn| aitvaras_store::project_code::get(conn, p));
        let state = row.unwrap().map(|row| row.state);
        state == Some(aitvaras_store::project_code::CodeState::Ready)
            && server.dir.path().join("target/app.txt").exists()
    })
    .await;
    let first = chat_on(&mac, &project).await;
    let second = chat_on(&mac, &project).await;
    // The first one's Ready never arrives: it stays arriving there.
    server.mesh.fail("moveReady", false, 1);
    server.mesh.fail("moveOutcome", false, 1000);
    let moving = {
        let core = mac.core.clone();
        let (chat, to) = (first.clone(), server.id());
        tokio::spawn(async move { core.move_chat(&chat, &to, MoveOptions::default()).await })
    };
    eventually(|| server.arriving(&first)).await;
    let refused = mac
        .core
        .move_chat(&second, &server.id(), MoveOptions::default())
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("arriving"), "{refused}");
    assert!(mac.owns(&second));
    assert_eq!(mac.status(&second), Some(chats::ChatStatus::Idle));
    moving.await.unwrap().unwrap_err();
    server.mesh.rules.lock().unwrap().clear();
    eventually(|| !server.arriving(&first)).await;
}

/// While a Move fills the project's folder, no other chat starts in it and
/// no download goes there: the folder is emptied if the Move fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chats_and_downloads_wait_for_a_git_move_that_is_arriving() {
    let (server, mac, _net, project) = pair_with(Duration::from_secs(60)).await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let repo = mac_repo(&mac);
    mac.core
        .set_project_folder(&project, Some(repo.to_string_lossy().into()))
        .await
        .unwrap();
    let chat = chat_on(&mac, &project).await;
    let target = folder(&server, "target");
    // It lasts longer than this test, also on a busy machine.
    server.mesh.fail("moveReady", false, 1);
    server.mesh.fail("moveOutcome", false, 1000);
    let moving = {
        let core = mac.core.clone();
        let (chat, to) = (chat.clone(), server.id());
        let options = MoveOptions {
            folder: Some(target.to_string_lossy().into()),
            ..MoveOptions::default()
        };
        tokio::spawn(async move { core.move_chat(&chat, &to, options).await })
    };
    eventually(|| server.arriving(&chat)).await;
    let set = |folder: PathBuf| {
        let folder = Some(folder.to_string_lossy().into_owned());
        server.core.set_project_folder(&project, folder)
    };
    let p: aitvaras_model::ProjectId = project.parse().unwrap();
    let launched = server.launcher.launched();

    // Its folder is still empty, and nobody said yet where the code is.
    let empty = folder(&server, "empty");
    set(empty.clone()).await.unwrap();
    server
        .store()
        .write(move |ctx| ctx.set_project_code(p, &aitvaras_model::ProjectCode::default()))
        .await
        .unwrap();
    let queued = |chat: &str| {
        let id: ChatId = chat.parse().unwrap();
        let read = server
            .store()
            .read(|conn| aitvaras_store::turns::queue(conn, id));
        read.unwrap().len()
    };
    let early = server
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Begin")
        .await
        .unwrap();
    assert_eq!(queued(&early), 1);
    assert_eq!(server.launcher.launched(), launched);

    set(target.clone()).await.unwrap();
    let other = server
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Look around")
        .await
        .unwrap();
    assert_eq!(queued(&other), 1);
    assert_eq!(server.launcher.launched(), launched);

    // Nor does a download start, wherever the folder is now.
    let elsewhere = folder(&server, "elsewhere");
    set(elsewhere.clone()).await.unwrap();
    eventually(|| {
        let row = server
            .store()
            .read(|conn| aitvaras_store::project_code::get(conn, p));
        row.unwrap()
            .is_some_and(|row| row.wanted && row.problem.contains("arriving"))
    })
    .await;
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    assert!(server.arriving(&chat));
    moving.abort();
}

/// What the Move wrote goes again when it fails, so the code is downloaded.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_that_waited_for_a_move_that_failed_starts_with_the_downloaded_code() {
    let (server, mac, _net, project) = pair_with(Duration::from_secs(5)).await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let repo = mac_repo(&mac);
    mac.core
        .set_project_folder(&project, Some(repo.to_string_lossy().into()))
        .await
        .unwrap();
    let chat = chat_on(&mac, &project).await;
    let target = folder(&server, "target");
    server.mesh.fail("moveReady", false, 1);
    server.mesh.fail("moveOutcome", false, 1000);
    let moving = {
        let core = mac.core.clone();
        let (chat, to) = (chat.clone(), server.id());
        let options = MoveOptions {
            folder: Some(target.to_string_lossy().into()),
            ..MoveOptions::default()
        };
        tokio::spawn(async move { core.move_chat(&chat, &to, options).await })
    };
    eventually(|| server.arriving(&chat)).await;
    let set = |folder: PathBuf| {
        let folder = Some(folder.to_string_lossy().into_owned());
        server.core.set_project_folder(&project, folder)
    };
    eventually(|| target.join(".git").exists()).await;
    set(target.clone()).await.unwrap();
    let launched = server.launcher.launched();
    let other = server
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Look around")
        .await
        .unwrap();
    let id: ChatId = other.parse().unwrap();
    let queued = |server: &Peer| {
        let read = server
            .store()
            .read(|conn| aitvaras_store::turns::queue(conn, id));
        read.unwrap().len()
    };
    assert_eq!(queued(&server), 1);
    assert_eq!(server.launcher.launched(), launched);

    moving.await.unwrap().unwrap_err();
    server.mesh.rules.lock().unwrap().clear();
    eventually(|| !server.arriving(&chat)).await;
    // The Mac still has the code, so the server gets it from there, as soon
    // as the Move ended: a busy folder is only looked at every 10 seconds.
    within(Duration::from_secs(8), || queued(&server) == 0).await;
    eventually(|| server.launcher.launched() == launched + 1).await;
    assert!(target.join("app.txt").exists());
}

/// A part whose bytes don't match the SHA-256 it was offered with is
/// refused before git ever sees it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_part_that_doesnt_match_its_hash_is_refused() {
    let (server, mac, net, project) = pair().await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let target = folder(&server, "target");
    server
        .core
        .set_project_folder(&project, Some(target.to_string_lossy().into()))
        .await
        .unwrap();
    let repo = folder(&mac, "plain");
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "one"]);
    let tip = git(&repo, &["rev-parse", "HEAD"]);
    let id = uuid::Uuid::new_v4();
    let name = format!("refs/aitvaras/moves/{id}");
    git(&repo, &["update-ref", &name, &tip]);
    git(&repo, &["bundle", "create", "-q", "b.bundle", &name]);
    let bundle = std::fs::read(repo.join("b.bundle")).unwrap();

    let _fake = fake_source(&net, &server, &project, bundle, &tip, id, true).await;
    eventually(|| server.moves(Role::Target) == [MoveState::Dropped]).await;
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
}

/// A paired target that claims it's ready with a digest of something else
/// (a compromised or buggy device): the source commits nothing and keeps
/// the chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ready_with_the_wrong_digest_commits_nothing() {
    let (server, mac, net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    let (fake, mut inbox) = net.join(device(8));
    let link = mac.mesh.inner.open_pairing().encode();
    fake.pair(&PairingLink::parse(&link).unwrap())
        .await
        .unwrap();
    approving::accept(&mac.core, mac.mesh.inner.trust(), fake.local_id()).await;
    let answers = Arc::new(Mutex::new(Vec::new()));
    let seen = answers.clone();
    let sender = fake.clone();
    let mac_id = mac.mesh.local_id();
    tokio::spawn(async move {
        while let Some(incoming) = inbox.recv().await {
            if let Some(hello) = approving::hello(&incoming.body) {
                incoming.reply(hello);
                continue;
            }
            let request: Envelope<Request> = serde_json::from_slice(&incoming.body).unwrap();
            let Request::App { body } = request.body else {
                continue;
            };
            let reply = match body["type"].as_str() {
                Some("moveCheck") => serde_json::json!({"type": "checked", "checked": {}}),
                _ => serde_json::json!({"type": "done"}),
            };
            incoming.reply(Envelope::new(Response::App { body: reply }).encode());
            if body["type"] == "moveOffer" {
                let id = body["offer"]["id"].clone();
                let (sender, seen) = (sender.clone(), seen.clone());
                tokio::spawn(async move {
                    let answer = send_as(
                        &sender,
                        mac_id,
                        serde_json::json!({"type": "moveReady", "id": id, "digest": "0".repeat(64)}),
                    )
                    .await;
                    seen.lock().unwrap().push(answer);
                });
            }
        }
    });
    let error = mac
        .core
        .move_chat(&chat, &device(8).to_hex(), MoveOptions::default())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("doesn't match"), "{error}");
    eventually(|| !answers.lock().unwrap().is_empty()).await;
    assert!(
        answers.lock().unwrap()[0].to_string().contains("aborted"),
        "{:?}",
        answers.lock().unwrap()
    );
    assert!(mac.owns(&chat));
    assert_eq!(mac.status(&chat), Some(chats::ChatStatus::Idle));
}

/// The Mac moves one of the server's chats to itself through the
/// server's screens: the server runs the Move, and the Mac gets the answer
/// once it's done.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paired_device_moves_another_devices_chat() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&server, &project).await;
    let remote = mac.core.on(&server.id()).unwrap();
    let preview = remote.preview_move(&chat, &mac.id(), None).await.unwrap();
    assert_eq!(preview.refused, None);
    let started = remote
        .move_chat(&chat, &mac.id(), MoveOptions::default())
        .await
        .unwrap();
    assert_eq!(started, MoveStarted::Moved);
    eventually(|| mac.owns(&chat)).await;
    assert!(!server.owns(&chat));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_device_directory_lists_this_device_and_paired_ones() {
    let (_server, mac, _net, _project) = pair().await;
    let directory = mac.core.device_directory();
    eventually(|| {
        directory
            .devices()
            .iter()
            .any(|d| d.name == "Server" && d.online && !d.this_device)
    })
    .await;
    let devices = directory.devices();
    assert_eq!(devices.iter().filter(|d| d.this_device).count(), 1);
    assert!(devices[0].this_device && devices[0].online);
    // Gone once the core is gone: never a dangling device list.
    let weak = std::sync::Arc::downgrade(&mac.core);
    drop(mac);
    if weak.upgrade().is_none() {
        assert!(directory.devices().is_empty());
    }
}

// MARK: Preparing the handover

fn prepare() -> MoveOptions {
    MoveOptions {
        prepare: true,
        ..MoveOptions::default()
    }
}

/// The notice rows of a chat's transcript.
fn notices(peer: &Peer, chat: &str) -> Vec<String> {
    peer.rows(chat)
        .into_iter()
        .filter_map(|json| {
            let row: serde_json::Value = serde_json::from_str(&json).ok()?;
            row["notice"].as_str().map(str::to_owned)
        })
        .collect()
}

/// The agent gets one turn to prepare: it is told where the chat goes,
/// as a system row, and the chat moves once that turn ends, with the
/// agent's handover in the transcript.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_agent_prepares_the_handover_before_the_chat_moves() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    let agent = mac.launcher.latest().await;

    let started = mac
        .core
        .move_chat(&chat, &server.id(), prepare())
        .await
        .unwrap();
    assert_eq!(started, MoveStarted::Preparing);
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Running)).await;
    eventually(|| agent.sent().len() == 2).await;
    let asked = agent.sent().pop().unwrap();
    assert!(
        asked.contains("moving this chat from `Mac` to `Server`") && asked.contains("commit"),
        "{asked}"
    );
    // Shown as a system row, never as the user's message.
    let rows = mac.rows(&chat);
    assert!(
        notices(&mac, &chat).iter().any(|n| n == &asked),
        "{rows:#?}"
    );
    assert!(
        !rows
            .iter()
            .any(|r| r.contains("\"row\":\"user\"") && r.contains("moving this chat"))
    );
    // A second Move waits for none of this: it's refused.
    let again = mac
        .core
        .move_chat(&chat, &server.id(), prepare())
        .await
        .unwrap_err();
    assert!(again.to_string().contains("already waiting"), "{again}");
    let preview = mac
        .core
        .preview_move(&chat, &server.id(), None)
        .await
        .unwrap();
    assert!(preview.refused.is_some());
    assert!(mac.owns(&chat), "nothing moves while the agent prepares");

    agent.emit(message("m2", "Handover: all saved."));
    agent.end_turn();
    eventually(|| server.owns(&chat)).await;
    assert!(!mac.owns(&chat));
    let rows = server.rows(&chat);
    assert!(
        rows.iter().any(|r| r.contains("Handover: all saved.")),
        "{rows:#?}"
    );
    // The policy checked the Move once.
    let p: aitvaras_model::ProjectId = project.parse().unwrap();
    let logged: std::collections::HashSet<_> = mac
        .store()
        .read(|conn| aitvaras_store::activity::range(conn, 1, u64::MAX >> 1))
        .unwrap()
        .into_iter()
        .filter(|e| e.tool == "chat.move" && e.project == Some(p))
        .map(|e| e.invocation)
        .collect();
    assert_eq!(logged.len(), 1);
}

/// In a git project, what the agent commits while preparing is what moves:
/// the target gets the commit, and nothing is left uncommitted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_commit_made_while_preparing_moves_with_the_branch() {
    let (server, mac, _net, project) = pair().await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let repo = mac_repo(&mac);
    mac.core
        .set_project_folder(&project, Some(repo.to_string_lossy().into()))
        .await
        .unwrap();
    let chat = chat_on(&mac, &project).await;
    let agent = mac.launcher.latest().await;
    let target = server.dir.path().join("checkout");
    mac.core
        .move_chat(
            &chat,
            &server.id(),
            MoveOptions {
                folder: Some(target.to_string_lossy().into()),
                move_anyway: false,
                prepare: true,
            },
        )
        .await
        .unwrap();
    eventually(|| agent.sent().len() == 2).await;
    let asked = agent.sent().pop().unwrap();
    assert!(asked.contains("git branch"), "{asked}");
    // The agent commits its work, as its project does it.
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "wip: ready to move"]);
    agent.end_turn();

    eventually(|| server.owns(&chat)).await;
    eventually(|| server.catch_up(&chat).is_some()).await;
    assert_eq!(git(&target, &["branch", "--show-current"]), "feature");
    assert_eq!(
        git(&target, &["log", "--format=%s"]),
        "wip: ready to move\nfirst"
    );
    assert_eq!(git(&target, &["status", "--porcelain"]), "");
}

/// Stopping the preparation calls the Move off: the chat stays, says why,
/// and can still be moved as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_the_preparation_cancels_the_move() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    let agent = mac.launcher.latest().await;
    mac.core
        .move_chat(&chat, &server.id(), prepare())
        .await
        .unwrap();
    eventually(|| agent.sent().len() == 2).await;
    mac.core.stop_chat(&chat).await.unwrap();
    agent.emit(aitvaras_testkit::agent::turn_ended(
        aitvaras_agents::TurnOutcome::Interrupted,
    ));
    eventually(|| {
        notices(&mac, &chat)
            .iter()
            .any(|n| n.contains("preparation was stopped"))
    })
    .await;
    assert!(mac.owns(&chat));
    assert!(!server.arriving(&chat) && !server.owns(&chat));
    assert!(mac.moves(Role::Source).is_empty(), "nothing was offered");

    // Moving it as it is still works.
    let started = mac
        .core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    assert_eq!(started, MoveStarted::Moved);
    eventually(|| server.owns(&chat)).await;
}

/// A preparation that fails (the CLI dies mid-turn) calls the Move off.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_preparation_cancels_the_move() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    let agent = mac.launcher.latest().await;
    mac.core
        .move_chat(&chat, &server.id(), prepare())
        .await
        .unwrap();
    eventually(|| agent.sent().len() == 2).await;
    agent.emit(aitvaras_agents::AgentEvent::Exited {
        failure: Some(aitvaras_agents::FailureKind::Crashed),
    });
    eventually(|| {
        notices(&mac, &chat)
            .iter()
            .any(|n| n.contains("preparation didn't finish"))
    })
    .await;
    assert_eq!(mac.status(&chat), Some(chats::ChatStatus::Failed));
    assert!(mac.owns(&chat) && !server.owns(&chat));
    assert!(mac.moves(Role::Source).is_empty());
}

/// An agent that can't run here (not installed, or not allowed) can't
/// prepare: the Move is called off instead of going ahead unprepared.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_whose_agent_cannot_start_is_called_off() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    // The CLI ends between turns; the next one can't start it.
    let agent = mac.launcher.latest().await;
    agent.emit(aitvaras_agents::AgentEvent::Exited { failure: None });
    mac.launcher
        .refuse
        .store(true, std::sync::atomic::Ordering::SeqCst);
    mac.core
        .move_chat(&chat, &server.id(), prepare())
        .await
        .unwrap();
    eventually(|| {
        notices(&mac, &chat)
            .iter()
            .any(|n| n.contains("The Move didn't happen"))
    })
    .await;
    assert!(mac.owns(&chat) && !server.owns(&chat));
    assert!(mac.moves(Role::Source).is_empty());
}

/// A Move the target would refuse costs no turn: it's refused before the
/// agent is asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_move_never_asks_the_agent() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    server
        .core
        .set_project_folder(&project, None)
        .await
        .unwrap();
    let chat = chat_on(&mac, &project).await;
    let agent = mac.launcher.latest().await;
    mac.core
        .move_chat(&chat, &server.id(), prepare())
        .await
        .unwrap_err();
    assert_eq!(agent.sent().len(), 1, "the agent wasn't asked");
    assert_eq!(mac.status(&chat), Some(chats::ChatStatus::Idle));
}

/// During a turn, a prepared Move waits for it, then asks the agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_prepared_move_during_a_turn_prepares_after_it() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = mac
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Long job")
        .await
        .unwrap();
    let agent = mac.launcher.latest().await;
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Running)).await;
    let started = mac
        .core
        .move_chat(&chat, &server.id(), prepare())
        .await
        .unwrap();
    assert_eq!(started, MoveStarted::AfterTurn);
    // The chat counts as running a moment before the agent gets it.
    eventually(|| agent.sent().len() == 1).await;
    agent.end_turn();
    eventually(|| agent.sent().len() == 2).await;
    assert!(mac.owns(&chat));
    agent.end_turn();
    eventually(|| server.owns(&chat)).await;
}

/// A paired device asks for a prepared Move: the source runs the
/// preparation under its own policy, as for its own Moves.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paired_device_asks_for_a_prepared_move() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&server, &project).await;
    let agent = server.launcher.latest().await;
    let remote = mac.core.on(&server.id()).unwrap();
    let started = remote.move_chat(&chat, &mac.id(), prepare()).await.unwrap();
    assert_eq!(started, MoveStarted::Preparing);
    eventually(|| agent.sent().len() == 2).await;
    let asked = agent.sent()[1].clone();
    assert!(asked.contains("from `Server` to `"), "{asked}");
    agent.end_turn();
    eventually(|| mac.owns(&chat)).await;
    assert!(!server.owns(&chat));
}

/// Asking for a prepared Move is a Move request like any other: a stranger
/// or a revoked device gets no turn started, and a garbled request is
/// refused without asking the agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_paired_device_can_have_the_agent_prepare_a_move() {
    let (server, mac, net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    let agent = mac.launcher.latest().await;
    let request = |prepare: serde_json::Value| {
        serde_json::json!({
            "type": "action",
            "action": {
                "type": "moveChat", "chat": chat, "to": server.id(),
                "options": {"folder": null, "moveAnyway": false, "prepare": prepare}
            }
        })
    };

    let (stranger, _inbox) = net.join(device(7));
    // It trusts the Mac, so that one is asked and refuses.
    stranger.trust().pin(mac.mesh.local_id());
    let refused = stranger
        .request(
            mac.mesh.local_id(),
            Envelope::new(Request::App {
                body: request(serde_json::json!(true)),
            })
            .encode(),
            Duration::from_secs(2),
        )
        .await;
    assert!(
        matches!(refused, Err(MeshError::NotPaired(_))),
        "{refused:?}"
    );

    let third = peer(&net, 3, "Phone", Duration::from_secs(2)).await;
    third
        .core
        .pair(&mac.mesh.inner.open_pairing().encode())
        .await
        .unwrap();
    // Refused as malformed; what counts is that no turn starts (below).
    let garbled = third
        .mesh
        .inner
        .request(
            mac.mesh.local_id(),
            Envelope::new(Request::App {
                body: request(serde_json::json!("yes")),
            })
            .encode(),
            Duration::from_secs(2),
        )
        .await
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    assert!(format!("{garbled:?}").contains("malformed"), "{garbled:?}");
    mac.core.unpair(&third.id()).await.unwrap();
    let revoked = third
        .mesh
        .inner
        .request(
            mac.mesh.local_id(),
            Envelope::new(Request::App {
                body: request(serde_json::json!(true)),
            })
            .encode(),
            Duration::from_secs(2),
        )
        .await;
    assert!(revoked.is_err(), "{revoked:?}");

    assert_eq!(agent.sent().len(), 1, "no preparation turn ran");
    assert_eq!(mac.status(&chat), Some(chats::ChatStatus::Idle));
    assert!(mac.owns(&chat) && !server.owns(&chat));
}

/// What the agent saves in a linked folder while preparing reaches the
/// other device through the folder's sync: the Move waits for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_prepared_move_waits_for_the_linked_folder_to_sync() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    let agent = mac.launcher.latest().await;
    mac.core
        .move_chat(&chat, &server.id(), prepare())
        .await
        .unwrap();
    eventually(|| agent.sent().len() == 2).await;
    write(&folder(&mac, "site").join("HANDOVER.md"), "done\n");
    agent.end_turn();
    eventually(|| {
        notices(&mac, &chat)
            .iter()
            .any(|n| n.starts_with("Waiting for the project's folder to sync"))
    })
    .await;
    assert!(mac.owns(&chat));
    // The sync delivers it.
    write(&folder(&server, "site").join("HANDOVER.md"), "done\n");
    eventually(|| server.owns(&chat)).await;
    assert!(!mac.owns(&chat));
}

/// A sync that never comes calls the prepared Move off; nothing moves.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_prepared_move_gives_up_when_the_folder_never_syncs() {
    let (server, mac, _net, project) = pair_with(Duration::from_millis(500)).await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    let agent = mac.launcher.latest().await;
    mac.core
        .move_chat(&chat, &server.id(), prepare())
        .await
        .unwrap();
    eventually(|| agent.sent().len() == 2).await;
    write(&folder(&mac, "site").join("HANDOVER.md"), "done\n");
    agent.end_turn();
    eventually(|| {
        notices(&mac, &chat)
            .iter()
            .any(|n| n.contains("The Move didn't happen") && n.contains("differs"))
    })
    .await;
    assert!(mac.owns(&chat) && !server.owns(&chat));
    assert_eq!(mac.status(&chat), Some(chats::ChatStatus::Idle));
    assert!(mac.moves(Role::Source).is_empty());
}

/// A Stop that arrives as the agent finishes still calls the Move off.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_racing_the_end_of_the_preparation_still_cancels() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    let agent = mac.launcher.latest().await;
    mac.core
        .move_chat(&chat, &server.id(), prepare())
        .await
        .unwrap();
    eventually(|| agent.sent().len() == 2).await;
    agent
        .late_interrupt
        .store(true, std::sync::atomic::Ordering::SeqCst);
    mac.core.stop_chat(&chat).await.unwrap();
    assert!(agent.interrupted.load(std::sync::atomic::Ordering::SeqCst));
    // Too late to interrupt: the agent completes the turn anyway.
    agent.end_turn();
    eventually(|| {
        notices(&mac, &chat)
            .iter()
            .any(|n| n.contains("preparation was stopped"))
    })
    .await;
    assert!(mac.owns(&chat) && !server.owns(&chat));
    assert!(mac.moves(Role::Source).is_empty());
}

/// The source signs its handover when it offers, but the target gets it
/// only in the answer that the Move committed: a Move that ends otherwise
/// leaves the target nothing to claim the chat with.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_handover_reaches_the_target_only_when_the_move_commits() {
    let (server, mac, _net, project) = pair_with(Duration::from_secs(1)).await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    server.mesh.fail("moveReady", false, 1);
    server.mesh.fail("moveOutcome", false, 1000);
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap_err();
    server.mesh.rules.lock().unwrap().clear();
    eventually(|| server.moves(Role::Target) == [MoveState::Dropped]).await;
    let saw_handover = |peer: &Peer| {
        peer.mesh
            .seen
            .lock()
            .unwrap()
            .iter()
            .any(|text| text.contains("\"handovers\":[{"))
    };
    assert!(!saw_handover(&server), "an aborted Move hands nothing over");

    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    // The answer reaches the target just after the source returns.
    eventually(|| saw_handover(&server)).await;
    let id: ChatId = chat.parse().unwrap();
    let kept = || {
        server
            .store()
            .read(move |c| aitvaras_store::mirrors::own_handovers(c, id))
            .unwrap()
    };
    eventually(|| kept().contains(&mac.id())).await;
}

/// Past the most Moves a chat's mirrors can prove, a Move is refused
/// with a reason instead of leaving the chat's mirrors stuck.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_that_moved_too_often_is_refused_with_a_reason() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    let id: ChatId = chat.parse().unwrap();
    mac.store()
        .write(move |ctx| aitvaras_store::mirrors::set_hops(ctx, id, 32))
        .await
        .unwrap();
    let error = mac
        .core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("moved 32 times"), "{error}");
    assert!(mac.owns(&chat));
    assert!(!server.arriving(&chat));
}

/// The source's answer that the Move committed is lost: the target asks
/// again and gets the handovers with that answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_commit_answer_still_brings_the_handover() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    server.mesh.fail("moveReady", true, 1);
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(|| server.owns(&chat)).await;
    let id: ChatId = chat.parse().unwrap();
    let kept = || {
        server
            .store()
            .read(move |c| aitvaras_store::mirrors::own_handovers(c, id))
            .unwrap()
    };
    eventually(|| kept().contains(&mac.id())).await;
}

/// Handovers that don't check are refused: the Move still completes, but
/// the target keeps no claim it can't prove.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn forged_handovers_are_refused_and_the_move_still_completes() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    server
        .mesh
        .forge
        .store(true, std::sync::atomic::Ordering::Relaxed);
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(|| server.owns(&chat)).await;
    eventually(|| {
        server
            .mesh
            .seen
            .lock()
            .unwrap()
            .iter()
            .any(|t| t.contains("\"sig\":\"AAAA"))
    })
    .await;
    let id: ChatId = chat.parse().unwrap();
    let kept = server
        .store()
        .read(move |c| aitvaras_store::mirrors::own_handovers(c, id))
        .unwrap();
    assert_eq!(kept, "[]");
}

/// A chat in a worktree on the Mac with one commit and uncommitted work
/// there; worktrees of both devices go under their test folders.
async fn worktree_chat(mac: &Peer, server: &Peer, project: &str) -> (String, PathBuf) {
    for peer in [mac, server] {
        let root = peer.dir.path().join("worktrees");
        peer.core
            .set_project_worktree_root(project, Some(root.to_string_lossy().into()))
            .await
            .unwrap();
    }
    let before = mac.launcher.launched();
    let chat = mac
        .core
        .start_chat_with(
            project,
            ChatAgent::ClaudeCode,
            "Fix it",
            None,
            true,
            &[],
            None,
            None,
        )
        .await
        .unwrap();
    eventually(|| mac.launcher.launched() > before).await;
    let agent = mac.launcher.latest().await;
    eventually(|| agent.sent().len() == 1).await;
    agent.end_turn();
    eventually(|| mac.status(&chat) == Some(chats::ChatStatus::Idle)).await;
    let path = PathBuf::from(registered(mac, &chat).unwrap().path);
    std::fs::write(path.join("done.txt"), "done\n").unwrap();
    git(&path, &["add", "done.txt"]);
    git(&path, &["commit", "-q", "-m", "chat work"]);
    std::fs::write(path.join("wip.txt"), "half\n").unwrap();
    (chat, path)
}

fn registered(peer: &Peer, chat: &str) -> Option<aitvaras_store::worktrees::WorktreeRecord> {
    let c: aitvaras_model::ChatId = chat.parse().unwrap();
    peer.store()
        .read(|conn| aitvaras_store::worktrees::get(conn, c))
        .unwrap()
}

/// The server's clone of the Mac's repository, as the project's folder.
async fn server_clone(server: &Peer, project: &str, repo: &Path) -> PathBuf {
    let clone = server.dir.path().join("clone");
    git(
        server.dir.path(),
        &["clone", "-q", &repo.to_string_lossy(), "clone"],
    );
    server
        .core
        .set_project_folder(project, Some(clone.to_string_lossy().into()))
        .await
        .unwrap();
    clone
}

/// A Mac repository whose checkout is clean, so a worktree chat can start.
async fn clean_repo(mac: &Peer, project: &str) -> PathBuf {
    let repo = mac_repo(mac);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "second"]);
    mac.core
        .set_project_folder(project, Some(repo.to_string_lossy().into()))
        .await
        .unwrap();
    repo
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worktree_chat_moving_into_a_busy_checkout_gets_a_worktree_there() {
    let (server, mac, _net, project) = pair().await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let repo = clean_repo(&mac, &project).await;
    let clone = server_clone(&server, &project, &repo).await;
    let (chat, mac_worktree) = worktree_chat(&mac, &server, &project).await;
    let branch = registered(&mac, &chat).unwrap().branch;

    // A chat runs in the server's checkout and has changes there.
    let busy = server
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Work here")
        .await
        .unwrap();
    eventually(|| server.status(&busy) == Some(chats::ChatStatus::Running)).await;
    std::fs::write(clone.join("app.txt"), "the other chat's edit\n").unwrap();

    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(|| server.owns(&chat)).await;
    eventually(|| server.catch_up(&chat).is_some()).await;

    // The server gave it a worktree on its own branch, work uncommitted.
    let there = registered(&server, &chat).expect("a worktree on the server");
    let path = PathBuf::from(&there.path);
    let root = server.dir.path().canonicalize().unwrap().join("worktrees");
    assert!(path.starts_with(&root), "{path:?}");
    assert_eq!(there.branch, branch);
    assert_eq!(git(&path, &["branch", "--show-current"]), branch);
    assert_eq!(git(&path, &["log", "-1", "--format=%s"]), "chat work");
    assert_eq!(git(&path, &["status", "--porcelain"]), "?? wip.txt");
    let note = server.catch_up(&chat).unwrap();
    assert!(note.contains("worktree of its own"), "{note}");
    // The busy checkout is as the other chat left it.
    assert_eq!(git(&clone, &["branch", "--show-current"]), "feature");
    assert_eq!(
        std::fs::read_to_string(clone.join("app.txt")).unwrap(),
        "the other chat's edit\n"
    );
    assert_eq!(git(&clone, &["for-each-ref", "refs/aitvaras"]), "");

    // The Mac removed its worktree once the Move committed; the branch stays.
    eventually(|| registered(&mac, &chat).is_none()).await;
    assert!(!mac_worktree.exists());
    git(&repo, &["rev-parse", "--verify", &branch]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worktree_chat_moving_into_an_idle_checkout_continues_there() {
    let (server, mac, _net, project) = pair().await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let repo = clean_repo(&mac, &project).await;
    let clone = server_clone(&server, &project, &repo).await;
    let (chat, mac_worktree) = worktree_chat(&mac, &server, &project).await;
    let branch = registered(&mac, &chat).unwrap().branch;

    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(|| server.owns(&chat)).await;
    eventually(|| server.catch_up(&chat).is_some()).await;

    // No worktree there: the chat continues in the checkout on its branch.
    assert!(registered(&server, &chat).is_none());
    assert_eq!(git(&clone, &["branch", "--show-current"]), branch);
    assert_eq!(git(&clone, &["status", "--porcelain"]), "?? wip.txt");
    eventually(|| registered(&mac, &chat).is_none()).await;
    assert!(!mac_worktree.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_moved_worktree_with_ignored_files_of_its_own_stays_on_the_source() {
    let (server, mac, _net, project) = pair().await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let repo = clean_repo(&mac, &project).await;
    server_clone(&server, &project, &repo).await;
    let (chat, mac_worktree) = worktree_chat(&mac, &server, &project).await;
    // Ignored, so it doesn't move, and only this worktree has it.
    std::fs::write(mac_worktree.join(".env"), "TOKEN=only-here\n").unwrap();

    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(|| server.owns(&chat)).await;
    eventually(|| server.catch_up(&chat).is_some()).await;
    eventually(|| registered(&mac, &chat).is_none()).await;
    assert_eq!(
        std::fs::read_to_string(mac_worktree.join(".env")).unwrap(),
        "TOKEN=only-here\n"
    );
    // Listed for cleanup, never deleted on its own.
    let unowned = mac.core.unowned_worktrees(&project).await.unwrap();
    assert!(
        unowned.iter().any(|p| Path::new(p) == mac_worktree),
        "{unowned:?}"
    );
}

/// Full access without a time limit is for the chat on this device: it
/// arrives in the mode before it, and with no trace of the open end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_moved_in_open_full_access_arrives_without_it() {
    let (server, mac, _net, project) = pair().await;
    linked(&mac, &server, &project).await;
    let chat = chat_on(&mac, &project).await;
    let id: aitvaras_model::ChatId = chat.parse().unwrap();
    mac.core.set_full_access(&chat, true).await.unwrap();
    assert!(
        mac.store()
            .read(|c| chats::get(c, id))
            .unwrap()
            .unwrap()
            .full_access_open
    );
    mac.core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(|| server.owns(&chat)).await;
    let record = server.store().read(|c| chats::get(c, id)).unwrap().unwrap();
    assert_eq!(record.mode, aitvaras_model::Mode::Ask);
    assert!(!record.full_access_open);
    assert_eq!(record.full_access_until_ms, None);
}

/// Both folders are empty, then the Mac's first chat makes the repository.
async fn new_git_project() -> (Peer, Peer, MemoryNetwork, String, String, PathBuf) {
    let (server, mac, net, project) = pair_with(Duration::from_secs(60)).await;
    set_storage(&mac, &server, &project, ProjectStorage::Git).await;
    let repo = folder(&mac, "repo");
    let target = folder(&server, "target");
    for (peer, at) in [(&mac, &repo), (&server, &target)] {
        peer.core
            .set_project_folder(&project, Some(at.to_string_lossy().into()))
            .await
            .unwrap();
    }
    let p: aitvaras_model::ProjectId = project.parse().unwrap();
    for peer in [&mac, &server] {
        eventually(|| {
            let row = peer
                .store()
                .read(|conn| aitvaras_store::project_code::get(conn, p));
            row.unwrap()
                .is_some_and(|row| row.state == aitvaras_store::project_code::CodeState::Ready)
        })
        .await;
    }
    let chat = chat_on(&mac, &project).await;
    assert_eq!(mac_repo(&mac), repo);
    (server, mac, net, project, chat, target)
}

fn queued_in(server: &Peer, chat: &str) -> usize {
    let id: ChatId = chat.parse().unwrap();
    let read = server
        .store()
        .read(|conn| aitvaras_store::turns::queue(conn, id));
    read.unwrap().len()
}

/// Whether something waits for the project's code because of a Move.
fn waits_for_move(server: &Peer, project: &str) -> bool {
    let p: aitvaras_model::ProjectId = project.parse().unwrap();
    let row = server
        .store()
        .read(|conn| aitvaras_store::project_code::get(conn, p));
    row.unwrap()
        .is_some_and(|row| row.wanted && row.problem.contains("arriving"))
}

/// Also when the project counted as ready before, with an empty folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_that_waits_for_a_move_starts_once_it_is_done() {
    let (server, mac, _net, project, chat, target) = new_git_project().await;
    server.mesh.hold(Some("moveFetch"));
    let moving = {
        let (core, chat, to) = (mac.core.clone(), chat.clone(), server.id());
        tokio::spawn(async move { core.move_chat(&chat, &to, MoveOptions::default()).await })
    };
    eventually(|| server.arriving(&chat)).await;
    let early = server
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Begin")
        .await
        .unwrap();
    assert_eq!(queued_in(&server, &early), 1);
    eventually(|| waits_for_move(&server, &project)).await;
    server.mesh.hold(None);
    moving.await.unwrap().unwrap();
    eventually(|| queued_in(&server, &early) == 0).await;
    assert!(target.join(".git").exists());
}

/// The attack on the user's work: a failed Move empties the folder it made
/// the repository in, so nobody works there before it's through.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_chat_starts_in_a_folder_that_a_move_may_empty_again() {
    let (server, mac, _net, project, chat, target) = new_git_project().await;
    server.mesh.fail("moveReady", false, 1);
    server.mesh.fail("moveOutcome", false, 100_000);
    let moving = {
        let (core, chat, to) = (mac.core.clone(), chat.clone(), server.id());
        tokio::spawn(async move { core.move_chat(&chat, &to, MoveOptions::default()).await })
    };
    eventually(|| target.join(".git").exists() && server.moves(Role::Target) == [MoveState::Ready])
        .await;
    let launched = server.launcher.launched();
    let other = server
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Look around")
        .await
        .unwrap();
    eventually(|| waits_for_move(&server, &project)).await;
    assert_eq!(queued_in(&server, &other), 1);
    assert_eq!(server.launcher.launched(), launched);

    // The user puts a file there, and the Mac calls it off: only what the
    // Move wrote goes, and the chat goes on.
    std::fs::write(target.join("mine.txt"), "mine").unwrap();
    moving.abort();
    server.mesh.rules.lock().unwrap().clear();
    eventually(|| !server.arriving(&chat)).await;
    assert!(target.join("mine.txt").exists());
    assert!(!target.join(".git").exists());
    eventually(|| queued_in(&server, &other) == 0).await;
}

/// A repository somebody put in the place of the Move's isn't taken away
/// when the Move fails, so a chat can start in it at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_starts_in_a_clone_that_replaced_the_moves_repository() {
    let (server, mac, _net, project, chat, target) = new_git_project().await;
    server.mesh.fail("moveReady", false, 1);
    server.mesh.fail("moveOutcome", false, 100_000);
    let moving = {
        let (core, chat, to) = (mac.core.clone(), chat.clone(), server.id());
        tokio::spawn(async move { core.move_chat(&chat, &to, MoveOptions::default()).await })
    };
    eventually(|| target.join(".git").exists() && server.moves(Role::Target) == [MoveState::Ready])
        .await;
    std::fs::remove_dir_all(&target).unwrap();
    let repo = mac.dir.path().join("repo");
    git(
        server.dir.path(),
        &[
            "clone",
            "-q",
            &repo.to_string_lossy(),
            &target.to_string_lossy(),
        ],
    );
    let other = server
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Look around")
        .await
        .unwrap();
    eventually(|| queued_in(&server, &other) == 0).await;
    assert!(server.arriving(&chat), "the Move isn't through yet");
    moving.abort();
}

/// A turn that works in the empty folder keeps it: a Move would replace the
/// folder under it, and empty it if the Move failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_leaves_the_empty_folder_of_a_running_turn_alone() {
    let (server, mac, _net, project, chat, target) = new_git_project().await;
    let early = server
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Begin")
        .await
        .unwrap();
    eventually(|| server.status(&early) == Some(chats::ChatStatus::Running)).await;
    let refused = mac
        .core
        .move_chat(&chat, &server.id(), MoveOptions::default())
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("is working"), "{refused}");

    server.launcher.latest().await.end_turn();
    eventually(|| server.status(&early) == Some(chats::ChatStatus::Idle)).await;
    // Its agent goes on by itself after the Move was offered.
    server.mesh.hold(Some("moveFetch"));
    let moving = {
        let (core, chat, to) = (mac.core.clone(), chat.clone(), server.id());
        tokio::spawn(async move { core.move_chat(&chat, &to, MoveOptions::default()).await })
    };
    eventually(|| server.arriving(&chat)).await;
    let working: ChatId = early.parse().unwrap();
    server
        .store()
        .write(move |ctx| chats::set_status(ctx, working, chats::ChatStatus::Running, None))
        .await
        .unwrap();
    std::fs::write(target.join(".DS_Store"), "").unwrap();
    server.mesh.hold(None);
    moving.await.unwrap().unwrap_err();
    eventually(|| !server.arriving(&chat)).await;
    assert!(target.join(".DS_Store").exists(), "the folder was replaced");
    assert!(!target.join(".git").exists());
    assert!(mac.owns(&chat));
}

#[path = "restricted/moves.rs"]
mod restricted_chats;

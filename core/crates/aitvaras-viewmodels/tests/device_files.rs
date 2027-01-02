//! Files between the user's devices (D51) over the in-memory mesh: what
//! arrives, what waits, what can't, and the attacks on that path.
#![allow(clippy::unwrap_used)]

mod approving;
mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_agents::PermissionPolicy;
use aitvaras_agents::launch::{LaunchSpec, Profile};
use aitvaras_mesh::{DeviceIdentity, MemoryMesh, MemoryNetwork, MemorySecretStore, Mesh};
use aitvaras_model::{ChatId, ProjectId, Risk, Tool, ToolOutput};
use aitvaras_peer::protocol::{Envelope, Request, Response};
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::{activity, device_files};
use aitvaras_testkit::{ManualClock, RecordingNotifier, SequentialIds};
use aitvaras_tools::{AitvarasTool, LaunchContext};
use aitvaras_viewmodels::device_files::{
    FileRow, FileState, FilesListener, FilesPatch, SendFileTool,
};
use aitvaras_viewmodels::{AgentSource, Core, CoreConfig, DeviceRole, MeshSetup};
use common::Deliveries;
use common::chat::FakeLauncher;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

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

struct Peer {
    core: Arc<Core>,
    mesh: MemoryMesh,
    notices: Arc<RecordingNotifier>,
    dir: tempfile::TempDir,
}

struct Files {
    now: Mutex<Vec<FileRow>>,
    deliveries: Deliveries,
}

impl FilesListener for Files {
    fn on_patches(&self, patches: Vec<FilesPatch>) {
        for FilesPatch::Reset { files, .. } in patches {
            *self.now.lock().unwrap() = files;
        }
        self.deliveries.bump();
    }
}

impl Files {
    fn new() -> Arc<Self> {
        Arc::new(Files {
            now: Mutex::default(),
            deliveries: Deliveries::new(),
        })
    }
    fn rows(&self) -> Vec<FileRow> {
        self.now.lock().unwrap().clone()
    }
}

impl Peer {
    fn id(&self) -> String {
        self.mesh.local_id().to_hex()
    }

    fn write(&self, name: &str, content: &[u8]) -> PathBuf {
        let path = self.dir.path().canonicalize().unwrap().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    async fn send(&self, to: &Peer, name: &str, content: &[u8]) -> String {
        let file = self.write(name, content);
        let sent = self.core.send_file(&to.id(), file.to_str().unwrap()).await;
        sent.unwrap().line
    }

    async fn here(&self) -> Vec<FileRow> {
        let files = self.core.files_here().await.unwrap();
        files.into_iter().map(|file| file.row).collect()
    }

    fn log(&self, tool: &str) -> Vec<String> {
        let entries = self.core.store().read(|c| activity::range(c, 1, 1000));
        (entries.unwrap().into_iter())
            .filter(|entry| entry.tool == tool)
            .map(|entry| format!("{entry:?}"))
            .collect()
    }

    /// How many files and folders are left of what was sent or arrived.
    fn on_disk(&self, kind: &str) -> usize {
        std::fs::read_dir(self.dir.path().join("state/files").join(kind))
            .map_or(0, |entries| entries.count())
    }

    async fn raw(&self, to: &Peer, body: Value) -> Value {
        let request = Envelope::new(Request::App { body }).encode();
        let wait = Duration::from_secs(10);
        let reply = self.mesh.request(to.mesh.local_id(), request, wait);
        let reply: Envelope<Response> = serde_json::from_slice(&reply.await.unwrap()).unwrap();
        match reply.body {
            Response::App { body } => body,
            other => panic!("{other:?}"),
        }
    }
}

/// A phone serves no screens and lets no device use it, like the real one.
async fn peer(net: &MemoryNetwork, n: u8, name: &'static str) -> Peer {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("state")).unwrap();
    let mut config = CoreConfig::new(dir.path().join("state/core.sqlite"));
    config.frame = Duration::from_millis(1);
    config.clock = Some(ManualClock::new());
    config.ids = Some(SequentialIds::with_prefix(u64::from(n)));
    config.agents = AgentSource::Custom {
        launcher: Arc::new(FakeLauncher::default()),
        input_ids: SequentialIds::with_prefix(100 + u64::from(n)),
    };
    config.home = Some(dir.path().join("home"));
    let notices = RecordingNotifier::new();
    let core = Core::open(config, notices.clone()).await.unwrap();
    let key = MemorySecretStore::default();
    let (mesh, inbox) = net.join_identity(DeviceIdentity::load_or_create(&key).unwrap());
    core.attach_mesh(MeshSetup {
        network: Arc::new(mesh.clone()),
        inbox,
        peers_file: dir.path().join("peers.json"),
        info: Arc::new(Info(name)),
        role: if name == "Server" {
            DeviceRole::Server
        } else {
            DeviceRole::Screen
        },
        serve_screens: name != "Phone",
    })
    .unwrap();
    Peer {
        core,
        mesh,
        notices,
        dir,
    }
}

/// The devices in one group. None may use another (D35).
async fn group(net: &MemoryNetwork, names: &[&'static str]) -> Vec<Peer> {
    let mut peers: Vec<Peer> = Vec::new();
    for (n, name) in names.iter().enumerate() {
        let new = peer(net, n as u8 + 1, name).await;
        if let Some(first) = peers.first() {
            let link = first.mesh.open_pairing().encode();
            new.core.pair(&link).await.unwrap();
            let others: Vec<&Arc<Core>> = peers.iter().map(|peer| &peer.core).collect();
            approving::let_in_by_any(&others, &new.core).await;
        }
        peers.push(new);
    }
    peers
}

async fn eventually(mut done: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !done().await {
        assert!(tokio::time::Instant::now() < deadline, "timed out");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn sha(content: &[u8]) -> String {
    let hash = Sha256::digest(content);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

fn offer(id: uuid::Uuid, name: &str, content: &[u8]) -> Value {
    json!({"type": "offerFile", "offer": {
        "id": id,
        "name": name,
        "info": {"bytes": content.len(), "sha256": sha(content)},
    }})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_reaches_a_phone_that_nobody_may_use() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Mac", "Phone"]).await;
    let [mac, phone] = peers.as_slice() else {
        panic!()
    };
    // Larger than one piece, and not a multiple of it.
    let content: Vec<u8> = (0..1_300_001u32).map(|n| (n % 251) as u8).collect();
    let screen = Files::new();
    let _open = phone.core.subscribe_files(screen.clone());

    assert_eq!(
        mac.send(phone, "out/Report.pdf", &content).await,
        "Sent to Phone."
    );
    screen.deliveries.until(|| screen.rows().len() == 1).await;
    let row = screen.rows().remove(0);
    assert_eq!(
        (row.name.as_str(), row.state),
        ("Report.pdf", FileState::New)
    );
    assert_eq!(row.line, "From Mac · 1.2 MB");

    // Nothing is left on the Mac.
    assert!(mac.here().await.is_empty());
    eventually(async || mac.on_disk("sent") == 0).await;

    // The user hears of it once.
    let said = phone.notices.posted();
    let said: Vec<_> = said.iter().filter(|n| n.id.starts_with("file-")).collect();
    assert_eq!(said.len(), 1);
    assert_eq!(said[0].title, "“Report.pdf” from Mac");

    // Both logs know of it.
    assert_eq!(mac.log("device.file.send").len(), 1);
    let received = phone.log("device.file.receive");
    assert!(
        received.len() == 1 && received[0].contains("Mac"),
        "{received:?}"
    );

    // Whole, for the user only, and nothing that runs.
    let path = phone.core.open_received_file(&row.device, &row.id).await;
    let path = PathBuf::from(path.unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), content);
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    #[cfg(target_os = "macos")]
    {
        let mark = std::process::Command::new("/usr/bin/xattr")
            .args(["-p", "com.apple.quarantine"])
            .arg(&path)
            .output()
            .unwrap();
        let mark = String::from_utf8(mark.stdout).unwrap();
        assert!(mark.contains("Aitvaras"), "{mark:?}");
    }
    screen
        .deliveries
        .until(|| screen.rows()[0].state == FileState::Opened)
        .await;

    phone.core.delete_file(&row.device, &row.id).await.unwrap();
    assert!(!path.exists());
    assert!(phone.here().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_for_a_device_that_is_away_arrives_when_it_is_back() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac", "Phone"]).await;
    let [server, mac, phone] = peers.as_slice() else {
        panic!()
    };
    net.set_online(phone.mesh.local_id(), false);
    assert_eq!(
        server.send(phone, "a.txt", b"first").await,
        "Phone gets it when it is reachable."
    );
    let waiting = server.here().await;
    assert_eq!(waiting[0].line, "Waits for Phone · 5 bytes");
    assert_eq!(waiting[0].state, FileState::Waiting);

    // Only the device it is for gets a piece of it.
    let chunk = json!({"type": "fileChunk", "id": waiting[0].id, "offset": 0});
    let reply = mac.raw(server, chunk.clone()).await;
    assert_eq!(reply["type"], "failed", "{reply}");

    net.bring_back(phone.mesh.local_id());
    eventually(async || {
        // Any contact sees it back.
        phone.core.look_for_devices().await;
        !phone.here().await.is_empty()
    })
    .await;
    eventually(async || server.here().await.is_empty()).await;
    // And nothing more once it arrived.
    let reply = phone.raw(server, chunk).await;
    assert_eq!(reply["type"], "failed", "{reply}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_takes_no_files_gets_none_until_the_user_tries_again() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Mac", "Phone"]).await;
    let [mac, phone] = peers.as_slice() else {
        panic!()
    };
    let switch = async |on: &str| {
        phone
            .core
            .set_setting("device.files.receive", None, Some(on), None)
            .await
            .unwrap();
    };
    switch("false").await;
    assert_eq!(
        mac.send(phone, "a.txt", b"hi").await,
        "“Receive files” is off on Phone."
    );
    assert!(phone.here().await.is_empty());
    assert_eq!(phone.on_disk("received") + phone.on_disk("arriving"), 0);
    assert!(
        phone
            .notices
            .posted()
            .iter()
            .all(|n| !n.id.starts_with("file-"))
    );
    // The user can see there what was turned down.
    assert!(phone.log("device.file.receive")[0].contains("Failed"));

    let row = mac.here().await.remove(0);
    assert_eq!(row.state, FileState::Stuck);
    switch("true").await;
    mac.core.retry_file(&row.id).await.unwrap();
    eventually(async || phone.here().await.len() == 1).await;
}

/// What a hacked device of the user's could try.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_offer_from_a_hostile_device_never_leaves_its_place() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Mac", "Phone"]).await;
    let [mac, phone] = peers.as_slice() else {
        panic!()
    };
    let nothing = |phone: &Peer| phone.on_disk("received") + phone.on_disk("arriving");

    // A file it can't give: no piece ever comes.
    let id = uuid::Uuid::from_u128(1);
    let reply = mac.raw(phone, offer(id, "a.txt", b"hi")).await;
    assert_eq!(reply["type"], "failed", "{reply}");
    eventually(async || nothing(phone) == 0).await;

    // Too large, or with a hash that is no hash.
    for info in [
        json!({"bytes": 400u64 * 1024 * 1024 + 1, "sha256": sha(b"")}),
        json!({"bytes": 1, "sha256": "../../x"}),
        json!({"bytes": u64::MAX, "sha256": sha(b"")}),
    ] {
        let mut bad = offer(uuid::Uuid::from_u128(2), "a", b"");
        bad["offer"]["info"] = info;
        let reply = mac.raw(phone, bad).await;
        assert_eq!(reply["type"], "failed", "{reply}");
    }

    // Other bytes than it offered: what waits on the sender is exchanged.
    net.set_online(phone.mesh.local_id(), false);
    mac.send(phone, "b.txt", b"good").await;
    let row = mac.here().await.remove(0);
    let copy = mac.dir.path().join("state/files/sent").join(&row.id);
    std::fs::write(copy.join("b.txt"), b"evil").unwrap();
    net.bring_back(phone.mesh.local_id());
    let id: uuid::Uuid = row.id.parse().unwrap();
    eventually(async || {
        // The Mac finds that its copy changed, and doesn't send it again and again.
        mac.core.look_for_devices().await;
        mac.here().await[0].state == FileState::Stuck
    })
    .await;
    let reply = mac.raw(phone, offer(id, "b.txt", b"good")).await;
    assert_ne!(reply["type"], "done", "{reply}");
    assert!(phone.here().await.is_empty());

    // A name that points elsewhere, or hides what it is.
    std::fs::write(copy.join("b.txt"), b"good").unwrap();
    let name = "../../../home/.zshrc\u{202e}fdp.exe";
    eventually(async || {
        // Another try of the Mac itself may be on its way.
        mac.raw(phone, offer(id, name, b"good")).await["type"] == "done"
    })
    .await;
    let here = phone.core.files_here().await.unwrap().remove(0);
    assert!(!here.row.name.contains(['/', '\u{202e}']), "{here:?}");
    let root = phone.dir.path().canonicalize().unwrap();
    let path = PathBuf::from(here.path.unwrap()).canonicalize().unwrap();
    assert!(path.starts_with(root.join("state/files/received")));
    assert!(!phone.dir.path().join("home/.zshrc").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_answer_stores_a_file_once_and_never_brings_it_back() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Mac", "Phone"]).await;
    let [mac, phone] = peers.as_slice() else {
        panic!()
    };
    mac.send(phone, "a.txt", b"hi").await;
    let row = phone.here().await.remove(0);
    let again = offer(row.id.parse().unwrap(), "a.txt", b"hi");
    assert_eq!(mac.raw(phone, again.clone()).await["type"], "done");
    assert_eq!(phone.here().await.len(), 1);
    phone.core.delete_file(&row.device, &row.id).await.unwrap();
    assert_eq!(mac.raw(phone, again).await["type"], "done");
    assert!(phone.here().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_device_sends_and_gets_nothing() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac", "Phone"]).await;
    let [server, mac, phone] = peers.as_slice() else {
        panic!()
    };
    net.set_online(phone.mesh.local_id(), false);
    mac.send(phone, "a.txt", b"for the phone").await;
    server.send(phone, "b.txt", b"too").await;
    assert_eq!(mac.on_disk("sent"), 1);
    // Also on a device that only hears of the removal.
    mac.core.unpair(&phone.id()).await.unwrap();
    eventually(async || mac.here().await.is_empty() && mac.on_disk("sent") == 0).await;
    eventually(async || server.here().await.is_empty() && server.on_disk("sent") == 0).await;
    let file = mac.write("c.txt", b"no");
    let phone = phone.id();
    let sent = mac.core.send_file(&phone, file.to_str().unwrap()).await;
    assert!(sent.is_err());
    assert_eq!(mac.on_disk("sent"), 0);

    // Nor is anything of it kept that was already on its way.
    let file = facts(1, &phone);
    let kept = mac.core.store();
    let kept = kept.write(move |ctx| device_files::add_received(ctx, &file, "Phone"));
    assert!(kept.await.is_err());
    assert!(mac.here().await.is_empty());
}

fn facts(n: u128, device: &str) -> device_files::FileFacts {
    device_files::FileFacts {
        id: uuid::Uuid::from_u128(n),
        device: device.to_owned(),
        name: "a".into(),
        bytes: 1,
        note: None,
        chat_title: None,
        agent: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_device_cannot_pile_up_files_on_another() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Mac", "Phone"]).await;
    let [mac, phone] = peers.as_slice() else {
        panic!()
    };
    let from = mac.id();
    phone
        .core
        .store()
        .write(move |ctx| {
            for n in 0..50 {
                assert!(device_files::add_received(ctx, &facts(n, &from), "Mac")?);
            }
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        mac.send(phone, "a.txt", b"hi").await,
        "Too many files wait on Phone. Open or delete some there first."
    );
}

/// On a server nobody opens a file: who lists them there has seen them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_goes_on_taking_files_once_they_were_listed() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Mac", "Server"]).await;
    let [mac, server] = peers.as_slice() else {
        panic!()
    };
    let from = mac.id();
    let store = server.core.store();
    store
        .write(move |ctx| {
            for n in 0..50 {
                device_files::add_received(ctx, &facts(n, &from), "Mac")?;
            }
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(server.core.list_files().await.unwrap().len(), 50);
    assert_eq!(mac.send(server, "a.txt", b"hi").await, "Sent to Server.");
}

/// Nor can an agent fill the device it runs on with files that wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_so_many_files_wait_for_a_device_that_is_away() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Mac", "Phone"]).await;
    let [mac, phone] = peers.as_slice() else {
        panic!()
    };
    net.set_online(phone.mesh.local_id(), false);
    let to = phone.id();
    mac.core
        .store()
        .write(move |ctx| {
            for n in 0..50 {
                assert!(device_files::add_sent(ctx, &facts(n, &to), "")?);
            }
            Ok(())
        })
        .await
        .unwrap();
    let file = mac.write("a.txt", b"hi");
    let sent = mac
        .core
        .send_file(&phone.id(), file.to_str().unwrap())
        .await;
    let said = sent.unwrap_err().to_string();
    assert!(said.contains("Too many files wait"), "{said}");
    assert_eq!(mac.on_disk("sent"), 0);
}

/// A file that can't get through doesn't hold up the others.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_fails_holds_up_no_other() {
    let net = MemoryNetwork::new();
    let server = peer(&net, 1, "Server").await;
    let other = stand_in(&net, &server, |body| {
        let fails = body["offer"]["name"] == "a.txt";
        let body = if fails {
            json!({"type": "failed", "message": "It broke off."})
        } else {
            json!({"type": "done"})
        };
        Some(Response::App { body })
    })
    .await;
    let device = other.local_id().to_hex();
    for (name, arrives) in [("a.txt", false), ("longer.txt", true)] {
        let file = server.write(name, name.as_bytes());
        let sent = server.core.send_file(&device, file.to_str().unwrap()).await;
        assert_eq!(sent.unwrap().arrived, arrives, "{name}");
    }
    let here = server.here().await;
    assert_eq!(here.len(), 1);
    assert_eq!(here[0].name, "a.txt");
}

/// What is deleted while it is being sent isn't called sent, and a file
/// whose copy is gone can still be deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_deleted_on_its_way_is_not_called_sent() {
    let net = MemoryNetwork::new();
    let server = peer(&net, 1, "Server").await;
    let asked = Arc::new(tokio::sync::Notify::new());
    let heard = asked.clone();
    let (deleted, go_on) = std::sync::mpsc::channel::<()>();
    let go_on = std::sync::Mutex::new(go_on);
    let other = stand_in(&net, &server, move |body| {
        if body["type"] == "offerFile" {
            heard.notify_one();
            let _ = tokio::task::block_in_place(|| go_on.lock().unwrap().recv());
            return Some(Response::App {
                body: json!({"type": "failed", "message": "It broke off."}),
            });
        }
        Some(Response::App {
            body: json!({"type": "done"}),
        })
    })
    .await;
    let device = other.local_id().to_hex();
    let file = server.write("a.txt", b"hi");
    let (core, to) = (server.core.clone(), device.clone());
    let sending = tokio::spawn(async move { core.send_file(&to, file.to_str().unwrap()).await });
    asked.notified().await;
    let row = server.here().await.remove(0);
    std::fs::remove_dir_all(server.dir.path().join("state/files/sent").join(&row.id)).unwrap();
    server.core.delete_file(&device, &row.id).await.unwrap();
    deleted.send(()).unwrap();
    let sent = sending.await.unwrap();
    assert!(sent.is_err(), "{sent:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_servers_files_show_and_go_only_where_the_user_allowed_it() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    mac.send(server, "a.txt", b"hi").await;
    let row = server.here().await.remove(0);
    let there = mac.core.on(&server.id()).unwrap();
    assert!(there.delete_file(&row.device, &row.id).await.is_err());
    assert_eq!(server.here().await.len(), 1);

    approving::may_use_each_other(&[&server.core, &mac.core]).await;
    let screen = Files::new();
    let _open = there.subscribe_files(screen.clone());
    screen
        .deliveries
        .until(|| screen.rows() == [row.clone()])
        .await;
    there.delete_file(&row.device, &row.id).await.unwrap();
    screen.deliveries.until(|| screen.rows().is_empty()).await;
}

/// A paired device that answers a message with what `answer` says.
async fn stand_in(
    net: &MemoryNetwork,
    to: &Peer,
    answer: impl Fn(Value) -> Option<Response> + Send + 'static,
) -> MemoryMesh {
    let id = aitvaras_mesh::DeviceId::from_hex(&"09".repeat(32)).unwrap();
    let (mesh, mut inbox) = net.join(id);
    let link = to.mesh.open_pairing().encode();
    let link = aitvaras_mesh::PairingLink::parse(&link).unwrap();
    mesh.pair(&link).await.unwrap();
    approving::accept(&to.core, to.mesh.trust(), id).await;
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
            // Unanswered, it holds the one who asked.
            match answer(body) {
                Some(reply) => incoming.reply(Envelope::new(reply).encode()),
                None => std::mem::forget(incoming),
            }
        }
    });
    mesh
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_older_device_gets_the_file_after_its_update() {
    let net = MemoryNetwork::new();
    let server = peer(&net, 1, "Server").await;
    let updated = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let now = updated.clone();
    let older = stand_in(&net, &server, move |body| {
        Some(
            if body["type"] != "offerFile" || now.load(std::sync::atomic::Ordering::SeqCst) {
                Response::App {
                    body: json!({"type": "done"}),
                }
            } else {
                Response::Error {
                    message: "malformed app message".into(),
                }
            },
        )
    })
    .await;
    let file = server.write("a.txt", b"hi");
    let device = older.local_id().to_hex();
    let sent = server
        .core
        .send_file(&device, file.to_str().unwrap())
        .await
        .unwrap();
    assert!(
        !sent.arrived && sent.line.starts_with("Update Aitvaras on"),
        "{sent:?}"
    );
    assert_eq!(server.here().await[0].state, FileState::Stuck);
    updated.store(true, std::sync::atomic::Ordering::SeqCst);
    // Whatever reaches it next takes what waits along.
    let file = server.write("b.txt", b"hello");
    server
        .core
        .send_file(&device, file.to_str().unwrap())
        .await
        .unwrap();
    eventually(async || server.here().await.is_empty()).await;
}

/// A phone in a pocket syncs rarely, but a file for it is news.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resting_phone_gets_its_file_at_once() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Phone"]).await;
    let [server, phone] = peers.as_slice() else {
        panic!()
    };
    phone.core.set_resting(true);
    let id = phone.mesh.local_id();
    eventually(async || server.mesh.resting().borrow().contains(&id)).await;
    server.send(phone, "a.txt", b"hi").await;
    eventually(async || phone.here().await.len() == 1).await;
    assert!(server.mesh.resting().borrow().contains(&id));
}

/// Attack: a device that offers many files at once and never sends them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_file_at_a_time_from_each_device() {
    let net = MemoryNetwork::new();
    let server = peer(&net, 1, "Server").await;
    let asked = Arc::new(tokio::sync::Notify::new());
    let heard = asked.clone();
    let slow = stand_in(&net, &server, move |body| {
        if body["type"] != "fileChunk" {
            return Some(Response::App {
                body: json!({"type": "done"}),
            });
        }
        heard.notify_one();
        None
    })
    .await;
    let send = |id: u128| {
        let body = offer(uuid::Uuid::from_u128(id), "a.txt", b"hi");
        let request = Envelope::new(Request::App { body }).encode();
        let (mesh, to) = (slow.clone(), server.mesh.local_id());
        async move { mesh.request(to, request, Duration::from_secs(10)).await }
    };
    let first = tokio::spawn(send(1));
    asked.notified().await;
    let second = String::from_utf8(send(2).await.unwrap()).unwrap();
    assert!(second.contains("on its way"), "{second}");
    first.abort();
    assert!(server.here().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_keeps_what_is_known_and_clears_the_rest() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Mac", "Phone"]).await;
    let [mac, phone] = peers.as_slice() else {
        panic!()
    };
    phone.send(mac, "in.txt", b"arrived").await;
    net.set_online(phone.mesh.local_id(), false);
    mac.send(phone, "out.txt", b"waits").await;
    let before = mac.core.files_here().await.unwrap();
    assert_eq!(before.len(), 2);
    let files = mac.dir.path().join("state/files");
    // What a crash in the middle leaves.
    for left in ["sent/left", "received/left", "arriving/left"] {
        std::fs::create_dir_all(files.join(left)).unwrap();
        std::fs::write(files.join(left).join("x"), b"half").unwrap();
    }
    mac.core.shutdown().await;
    let mut config = CoreConfig::new(mac.dir.path().join("state/core.sqlite"));
    config.home = Some(mac.dir.path().join("home"));
    config.agents = AgentSource::Custom {
        launcher: Arc::new(FakeLauncher::default()),
        input_ids: SequentialIds::with_prefix(200),
    };
    let again = Core::open(config, RecordingNotifier::new()).await.unwrap();
    for left in ["sent/left", "received/left", "arriving/left"] {
        assert!(!files.join(left).exists(), "{left}");
    }
    assert_eq!(again.files_here().await.unwrap().len(), 2);
    assert_eq!((mac.on_disk("sent"), mac.on_disk("received")), (1, 1));
    let arrived = before.into_iter().find_map(|file| file.path).unwrap();
    assert_eq!(std::fs::read(arrived).unwrap(), b"arrived");
    again.shutdown().await;
}

// MARK: The agent's tool

fn launch(peer: &Peer, policy: PermissionPolicy, one_shot: bool) -> LaunchContext {
    let cwd = peer.dir.path().canonicalize().unwrap().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let (_, state) = tokio::sync::watch::channel(aitvaras_tools::CallState {
        mode: aitvaras_model::Mode::Auto,
        turn: None,
    });
    let spec = LaunchSpec {
        policy,
        one_shot,
        ..LaunchSpec::new(cwd, Profile::default_home("default"))
    };
    let chat = ChatId(uuid::Uuid::from_u128(7));
    LaunchContext::new(&spec, "claude", Some(chat), Some(ProjectId::GENERAL), state)
}

/// As the policy calls it: everything looked up first, then the yes.
async fn call(tool: &Arc<dyn Tool>, input: Value) -> Result<(Value, String, ToolOutput), String> {
    let fixed = tool.fixed(&input).await.map_err(|e| e.to_string())?;
    let fixed = fixed.unwrap();
    let words = fixed.tool.describe(&fixed.input);
    let output = fixed.tool.run(fixed.input.clone()).await;
    output
        .map(|output| (fixed.input, words, output))
        .map_err(|e| e.to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_sends_only_what_its_chats_folder_has() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Phone"]).await;
    let [server, phone] = peers.as_slice() else {
        panic!()
    };
    let factory = SendFileTool::new(&server.core);
    let context = launch(server, PermissionPolicy::Auto, false);
    let tool = factory.for_launch(&context).expect("offered in a chat");
    assert_eq!(tool.definition().risk, Risk::ReversibleWrite);

    server.write("work/build/app.bin", b"a build");
    let input = json!({"path": "build/app.bin", "device": "phone", "note": "The\nnew one"});
    let (shown, words, output) = call(&tool, input).await.unwrap();
    assert_eq!(
        shown,
        json!({"file": "build/app.bin", "size": "7 bytes", "device": "Phone", "note": "The new one"})
    );
    assert_eq!(words, "Send “app.bin” (7 bytes) to Phone");
    assert_eq!(output.summary, "Sent to Phone.");
    let row = phone.here().await.remove(0);
    assert_eq!(row.note.as_deref(), Some("The new one"));
    assert!(phone.log("device.file.receive")[0].contains("claude"));

    // Nothing from outside, through no link, no second name and not git's.
    server.write("secret.txt", b"no");
    server.write("work/.git/config", b"a login");
    server.write("state/key", b"no");
    let work = context.cwd.clone();
    std::os::unix::fs::symlink(work.join("../secret.txt"), work.join("link")).unwrap();
    std::os::unix::fs::symlink(work.join(".."), work.join("up")).unwrap();
    // Another file: the second name alone would keep this one's first one in.
    server.write("other.txt", b"no");
    std::fs::hard_link(work.join("../other.txt"), work.join("second")).unwrap();
    let outside = work.join("../secret.txt").display().to_string();
    for path in [
        "../secret.txt",
        outside.as_str(),
        "link",
        "up/secret.txt",
        "up/state/key",
        "second",
        ".git/config",
        "build/../.git/config",
        "build",
        "missing",
        "",
    ] {
        let sent = call(&tool, json!({"path": path, "device": "Phone"})).await;
        assert!(sent.is_err(), "{path}: {sent:?}");
    }
    for device in ["Server", "Tablet", ""] {
        let sent = call(&tool, json!({"path": "build/app.bin", "device": device})).await;
        assert!(sent.is_err(), "{device}: {sent:?}");
    }
    assert_eq!(phone.here().await.len(), 1);
    assert!(server.here().await.is_empty());
}

/// A name two devices share picks neither; the code of one picks that one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_never_guesses_between_devices_of_one_name() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Phone", "Phone"]).await;
    let [server, one, two] = peers.as_slice() else {
        panic!()
    };
    let context = launch(server, PermissionPolicy::Auto, false);
    let tool = SendFileTool::new(&server.core)
        .for_launch(&context)
        .unwrap();
    server.write("work/a.txt", b"hi");
    let said = call(&tool, json!({"path": "a.txt", "device": "Phone"}))
        .await
        .unwrap_err();
    let code = aitvaras_store::accepted::short_code(&two.id());
    assert!(
        said.contains("Several devices") && said.contains(&code),
        "{said}"
    );
    call(&tool, json!({"path": "a.txt", "device": code}))
        .await
        .unwrap();
    eventually(async || two.here().await.len() == 1).await;
    assert!(one.here().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_changes_while_its_card_waits_is_not_sent() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Phone"]).await;
    let [server, phone] = peers.as_slice() else {
        panic!()
    };
    let context = launch(server, PermissionPolicy::Auto, false);
    let tool = SendFileTool::new(&server.core)
        .for_launch(&context)
        .unwrap();
    server.write("work/a.txt", b"shown");
    let input = json!({"path": "a.txt", "device": "Phone"});
    let fixed = tool.fixed(&input).await.unwrap().unwrap();
    // A yes is for one file: the card offers nothing that lasts.
    assert!(!fixed.tool.remembers() && !tool.remembers());
    server.write("work/a.txt", b"other");
    let error = fixed.tool.run(fixed.input).await.unwrap_err().to_string();
    assert!(error.contains("changed"), "{error}");
    assert!(server.here().await.is_empty() && phone.here().await.is_empty());
    assert_eq!(server.on_disk("sent"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lockdown_and_background_jobs_never_get_the_tool() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server"]).await;
    let factory = SendFileTool::new(&peers[0].core);
    let locked = launch(&peers[0], PermissionPolicy::Lockdown, false);
    assert!(factory.for_launch(&locked).is_none());
    let job = launch(&peers[0], PermissionPolicy::Auto, true);
    assert!(factory.for_launch(&job).is_none());
}

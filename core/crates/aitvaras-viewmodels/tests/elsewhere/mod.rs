//! A "Mac" that may use a "server" with a chat on it, over a mesh in memory
//! that keeps what was sent, for attacks.
#![allow(clippy::unwrap_used, dead_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_agents::transcript::Row;
use aitvaras_mesh::{DeviceId, DeviceIdentity, MemoryMesh, MemoryNetwork, MemorySecretStore, Mesh};
use aitvaras_model::{ChatId, ProjectId};
use aitvaras_peer::protocol::{Envelope, Request, Response};
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::chats;
use aitvaras_testkit::{RecordingNotifier, SequentialIds};
use aitvaras_viewmodels::{AgentSource, Core, CoreConfig, DeviceRole, MeshSetup, RemoteDevice};
use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::approving;

#[derive(Debug)]
struct Info;

impl PeerHost for Info {
    fn app_version(&self) -> String {
        "1.0.0".into()
    }
    fn status(&self) -> StatusReport {
        StatusReport::default()
    }
}

/// What reaches a device, and whether its answers are lost.
#[derive(Default)]
pub struct Wire {
    pub seen: Mutex<Vec<Vec<u8>>>,
    /// Requests for a command go in, their answers don't come out.
    pub deaf: AtomicBool,
    /// Like `deaf`, but the asking side waits for as long as this is on.
    pub held: AtomicBool,
    /// Requests with one of these are unknown here, as to an older version.
    pub unknown: Mutex<Vec<&'static str>>,
    /// The next request with this is noted in `seen` and goes nowhere.
    pub drops: Mutex<Option<&'static str>>,
    /// Every request for a picture gets these bytes instead.
    pub lies: Mutex<Option<Vec<u8>>>,
}

/// What a device that isn't honest answers.
fn lie(body: &[u8], bytes: &[u8]) -> Option<Vec<u8>> {
    let asked = String::from_utf8_lossy(body);
    let body = if asked.contains(r#""type":"openPicture""#) {
        let sha256: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let info = json!({ "bytes": bytes.len(), "sha256": sha256 });
        json!({ "type": "projectFile", "lease": Uuid::new_v4(), "info": info })
    } else if asked.contains(r#""type":"projectFileChunk""#) {
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        json!({ "type": "chunk", "data": data, "total": bytes.len() })
    } else {
        return None;
    };
    Some(Envelope::new(Response::App { body }).encode())
}

impl Wire {
    /// The requests that contain `part`, as they came.
    pub fn with(&self, part: &str) -> Vec<Vec<u8>> {
        let seen = self.seen.lock().unwrap();
        let has = |body: &&Vec<u8>| String::from_utf8_lossy(body).contains(part);
        seen.iter().filter(has).cloned().collect()
    }
}

pub struct Peer {
    pub core: Arc<Core>,
    pub mesh: MemoryMesh,
    pub id: DeviceId,
    pub dir: tempfile::TempDir,
    pub wire: Arc<Wire>,
}

pub async fn peer(net: &MemoryNetwork, n: u64, role: DeviceRole) -> Peer {
    let dir = tempfile::tempdir().unwrap();
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.frame = Duration::from_millis(1);
    config.ids = Some(SequentialIds::with_prefix(n));
    config.agents = AgentSource::Disabled;
    // Never the shell files of whoever runs the tests.
    config.home = Some(dir.path().to_path_buf());
    let core = Core::open(config, RecordingNotifier::new()).await.unwrap();
    let key = DeviceIdentity::load_or_create(&MemorySecretStore::default()).unwrap();
    let id = key.id();
    let (mesh, mut all) = net.join_identity(key);
    let wire = Arc::new(Wire::default());
    let (forward, inbox) = tokio::sync::mpsc::channel(32);
    let seen = wire.clone();
    tokio::spawn(async move {
        while let Some(incoming) = all.recv().await {
            seen.seen.lock().unwrap().push(incoming.body.clone());
            let unknown = seen.unknown.lock().unwrap().clone();
            if unknown
                .iter()
                .any(|part| String::from_utf8_lossy(&incoming.body).contains(part))
            {
                // As every release answers.
                let message = "the other device answered: malformed app message".to_owned();
                incoming.reply(Envelope::new(Response::Error { message }).encode());
                continue;
            }
            let asked = String::from_utf8_lossy(&incoming.body).into_owned();
            let drops = |part: &mut &str| asked.contains(*part);
            if seen.drops.lock().unwrap().take_if(drops).is_some() {
                drop(incoming);
                continue;
            }
            let lies = seen.lies.lock().unwrap().clone();
            if let Some(answer) = lies.and_then(|bytes| lie(&incoming.body, &bytes)) {
                incoming.reply(answer);
                continue;
            }
            let command = String::from_utf8_lossy(&incoming.body).contains(r#""type":"command""#);
            if command && seen.deaf.load(Ordering::SeqCst) {
                // Held until the asking side gives up.
                drop(incoming);
                continue;
            }
            if command && seen.held.load(Ordering::SeqCst) {
                let seen = seen.clone();
                tokio::spawn(async move {
                    while seen.held.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    drop(incoming);
                });
                continue;
            }
            if forward.send(incoming).await.is_err() {
                return;
            }
        }
    });
    core.attach_mesh(MeshSetup {
        network: Arc::new(mesh.clone()),
        inbox,
        peers_file: dir.path().join("peers.json"),
        info: Arc::new(Info),
        role,
        serve_screens: true,
    })
    .unwrap();
    Peer {
        core,
        mesh,
        id,
        dir,
        wire,
    }
}

/// A server with a chat whose agent answered with `answers`, from row 1, and
/// a Mac that may use it.
pub struct Devices {
    pub server: Peer,
    pub mac: Peer,
    pub chat: String,
    pub net: MemoryNetwork,
}

/// An answer that suggests `command`.
pub fn suggests(command: &str) -> String {
    format!("Run this:\n\n```bash\n{command}\n```\n")
}

fn answer(text: &str) -> String {
    serde_json::to_string(&Row::Assistant {
        item: "a".into(),
        text: text.into(),
        commentary: false,
        suggestions: Vec::new(),
    })
    .unwrap()
}

pub async fn add_chat(peer: &Peer, answers: &[String]) -> String {
    let chat = ChatId(Uuid::new_v4());
    let rows: Vec<(u64, String)> = answers
        .iter()
        .zip(1..)
        .map(|(text, seq)| (seq, answer(text)))
        .collect();
    peer.core
        .store()
        .write(move |ctx| {
            let new = chats::NewChat::by_user(chat, ProjectId::GENERAL, "claude", "Site");
            chats::create(ctx, &new)?;
            chats::write_rows(ctx, chat, &rows)?;
            Ok(())
        })
        .await
        .unwrap();
    chat.to_string()
}

pub async fn devices(answers: &[String]) -> Devices {
    let net = MemoryNetwork::new();
    let server = peer(&net, 1, DeviceRole::Server).await;
    let mac = peer(&net, 2, DeviceRole::Screen).await;
    let link = server.mesh.open_pairing().encode();
    mac.core.pair(&link).await.unwrap();
    approving::may_use_each_other(&[&server.core, &mac.core]).await;
    let folder = server.dir.path().join("site");
    std::fs::create_dir(&folder).unwrap();
    let folder = folder.to_string_lossy().into_owned();
    server
        .core
        .set_project_folder(&ProjectId::GENERAL.to_string(), Some(folder))
        .await
        .unwrap();
    let chat = add_chat(&server, answers).await;
    Devices {
        server,
        mac,
        chat,
        net,
    }
}

impl Devices {
    /// The server as the Mac's app has it.
    pub fn remote(&self) -> RemoteDevice {
        self.mac.core.on(&self.server.id.to_hex()).unwrap()
    }

    pub async fn allow(&self, peer: &Peer, allowed: bool) {
        self.server
            .core
            .set_device_access(&peer.id.to_hex(), allowed, None)
            .await
            .unwrap();
    }
}

/// Sends an app message as `from`'s own key would, past its core.
pub async fn raw(from: &Peer, to: &Peer, body: Value) -> Option<Value> {
    send_again(from, to, Envelope::new(Request::App { body }).encode()).await
}

pub async fn send_again(from: &Peer, to: &Peer, request: Vec<u8>) -> Option<Value> {
    let answer = from.mesh.request(to.id, request, Duration::from_secs(20));
    let answer: Envelope<Response> = serde_json::from_slice(&answer.await.ok()?).unwrap();
    match answer.body {
        Response::App { body } => Some(body),
        other => Some(json!({ "type": format!("{other:?}") })),
    }
}

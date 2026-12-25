//! #161 end to end: mirrors through `aitvarasd` as a real process over real
//! QUIC. A headless "Mac" and a headless "Phone" are each paired with the
//! server only, never with each other, and are never online together. The
//! Mac's chat reaches the Phone through the server, a deletion follows the
//! same way, and the Phone continues the chat while its owner is gone.

#[path = "../../../crates/aitvaras-viewmodels/tests/approving/mod.rs"]
mod approving;

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aitvaras_agents::{Agent, AgentEvent, AgentKind, Role, SessionStart};
use aitvaras_mesh::{MemorySecretStore, PairingLink, QuicConfig, QuicMesh, TrustStore};
use aitvaras_model::{ChatId, NoNotifier, ProjectId};
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::{chats, mirrors, moves, ops};
use aitvaras_testkit::{FakeAgent, SequentialIds};
use aitvaras_viewmodels::{AgentSource, ChatAgent, ChatMode, Core, CoreConfig, MeshSetup};

const BIN: &str = env!("CARGO_BIN_EXE_aitvarasd");
const WAIT: Duration = Duration::from_secs(20);

struct Server {
    child: Child,
    lines: Arc<Mutex<Vec<String>>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn log(&self) -> String {
        self.lines.lock().expect("log").join("\n")
    }

    fn wait_for(&self, needle: &str) {
        let deadline = Instant::now() + WAIT;
        while !self.log().contains(needle) {
            assert!(Instant::now() < deadline, "never logged {needle:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

struct Env {
    root: tempfile::TempDir,
}

impl Env {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("dir");
        std::fs::create_dir_all(root.path().join("home")).expect("dir");
        Env { root }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(BIN);
        cmd.env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/local/bin")
            .env("HOME", self.root.path().join("home"))
            .env("AITVARASD_STATE_DIR", self.root.path().join("state"))
            .env("AITVARASD_LOG_LEVEL", "debug");
        cmd
    }

    fn start(&self) -> Server {
        let mut child = self
            .command()
            .arg("run")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn");
        let stderr = child.stderr.take().expect("stderr");
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                sink.lock().expect("log").push(line);
            }
        });
        let server = Server { child, lines };
        server.wait_for("aitvarasd started");
        let socket = self.root.path().join("state/control.sock");
        let deadline = Instant::now() + WAIT;
        while !socket.exists() {
            assert!(Instant::now() < deadline, "no control socket");
            std::thread::sleep(Duration::from_millis(10));
        }
        server
    }

    fn pairing_link(&self) -> String {
        self.pairing_link_with(&[])
    }

    fn pairing_link_with(&self, args: &[&str]) -> String {
        let out = self
            .command()
            .arg("pair")
            .args(args)
            .output()
            .expect("pair");
        let text = String::from_utf8_lossy(&out.stdout);
        let line = text
            .lines()
            .find(|l| l.starts_with("aitvaras"))
            .unwrap_or_else(|| {
                let error = String::from_utf8_lossy(&out.stderr);
                panic!("no link in {text}: {error}")
            });
        let port: u16 = std::fs::read_to_string(self.root.path().join("state/port"))
            .expect("port")
            .trim()
            .parse()
            .expect("port");
        let mut link = PairingLink::parse(line).expect("link");
        link.addrs = vec![SocketAddr::from(([127, 0, 0, 1], port))];
        link.encode()
    }

    /// The server's database, read beside the running process.
    fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open_with_flags(
            self.root.path().join("state/aitvaras.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("db")
    }

    fn mirror(&self, chat: ChatId) -> Option<mirrors::Mirror> {
        mirrors::get(&self.db(), chat).ok().flatten()
    }
}

#[derive(Debug)]
struct Info(&'static str);

impl PeerHost for Info {
    fn app_version(&self) -> String {
        aitvarasd::VERSION.to_owned()
    }
    fn status(&self) -> StatusReport {
        StatusReport {
            name: self.0.into(),
            ..StatusReport::default()
        }
    }
}

/// The Mac's agents are scripted fakes.
#[derive(Debug, Default)]
struct Launcher(Mutex<Vec<Arc<FakeAgent>>>);

#[async_trait::async_trait]
impl aitvaras_chat::Launcher for Launcher {
    async fn launch(
        &self,
        _kind: AgentKind,
        _cwd: &Path,
        _start: SessionStart,
        _mode: aitvaras_chat::LaunchMode,
    ) -> Result<Arc<dyn Agent>, aitvaras_chat::LaunchError> {
        let agent = FakeAgent::new();
        self.0.lock().expect("lock").push(agent.clone());
        Ok(agent)
    }
}

struct Mac {
    core: Arc<Core>,
    launcher: Arc<Launcher>,
    dir: tempfile::TempDir,
}

async fn device(name: &'static str) -> Mac {
    let dir = tempfile::tempdir().expect("dir");
    let launcher = Arc::new(Launcher::default());
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.agents = AgentSource::Custom {
        launcher: launcher.clone(),
        input_ids: SequentialIds::new(),
    };
    let core = Core::open(config, Arc::new(NoNotifier))
        .await
        .expect("core");
    let peers_file = dir.path().join("peers.json");
    let identity = core
        .device_identity(Arc::new(MemorySecretStore::new()), &peers_file)
        .await
        .expect("identity");
    let (mesh, inbox) = QuicMesh::start(
        identity,
        TrustStore::new(),
        QuicConfig::outgoing_only(([127, 0, 0, 1], 0).into()),
    )
    .await
    .expect("mesh");
    core.attach_mesh(MeshSetup {
        network: Arc::new(mesh),
        inbox,
        peers_file,
        info: Arc::new(Info(name)),
        role: aitvaras_viewmodels::DeviceRole::Screen,
        serve_screens: false,
    })
    .expect("attach");
    Mac {
        core,
        launcher,
        dir,
    }
}

async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A finished chat on the Mac, in `project`.
async fn chat_on(mac: &Mac, project: &str, title: &str) -> String {
    let before = mac.launcher.0.lock().expect("lock").len();
    let chat = mac
        .core
        .start_chat_in_mode(project, ChatAgent::ClaudeCode, title, ChatMode::Ask)
        .await
        .expect("chat");
    eventually("the agent launches", || {
        mac.launcher.0.lock().expect("lock").len() > before
    })
    .await;
    let agent = mac
        .launcher
        .0
        .lock()
        .expect("lock")
        .last()
        .cloned()
        .expect("agent");
    agent.emit(AgentEvent::Message {
        item: "m1".into(),
        role: Role::Assistant,
        text: "Day one: the museum".into(),
        commentary: false,
        input: None,
    });
    // The user's own name, so no name of Aitvaras's own replaces it later.
    mac.core.rename_chat(&chat, title).await.expect("rename");
    agent.end_turn();
    let id: ChatId = chat.parse().expect("chat id");
    eventually("the turn ends", || {
        mac.core
            .store()
            .read(|conn| chats::get(conn, id))
            .ok()
            .flatten()
            .is_some_and(|c| c.status == chats::ChatStatus::Idle)
    })
    .await;
    chat
}

impl Mac {
    fn mirror(&self, chat: ChatId) -> Option<mirrors::Mirror> {
        self.core
            .store()
            .read(|conn| mirrors::get(conn, chat))
            .expect("read")
    }

    fn buried(&self, chat: ChatId) -> bool {
        self.core
            .store()
            .read(|conn| mirrors::is_deleted(conn, chat))
            .expect("read")
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mirrors_and_deletions_pass_through_the_server_to_a_device_that_never_meets_the_owner() {
    let env = Env::new();
    let server = env.start();

    // The Mac pairs, makes a project and two chats; the server keeps copies.
    let mac = device("test mac").await;
    mac.core.pair(&env.pairing_link()).await.expect("pair");
    let project = mac.core.create_project("Trips").await.expect("project").id;
    let p: ProjectId = project.parse().expect("project id");
    eventually("the project reaches the server", || {
        ops::get_project(&env.db(), p).ok().flatten().is_some()
    })
    .await;
    let folder = mac.dir.path().join("trips");
    std::fs::create_dir_all(&folder).expect("dir");
    mac.core
        .set_project_folder(&project, Some(folder.to_string_lossy().into()))
        .await
        .expect("folder");
    let kept: ChatId = chat_on(&mac, &project, "Rome").await.parse().expect("id");
    let gone: ChatId = chat_on(&mac, &project, "Old trip")
        .await
        .parse()
        .expect("id");
    eventually("the server mirrors both chats", || {
        env.mirror(kept).is_some_and(|m| m.head.rows >= 2) && env.mirror(gone).is_some()
    })
    .await;
    assert_eq!(
        env.mirror(kept).expect("mirror").head.owner_name,
        "test mac"
    );

    // The Mac deletes one (the card is approved here), then goes away.
    let card = mac.core.delete_chat(&gone.to_string()).await.expect("card");
    mac.core.approve(&card, false).await.expect("approve");
    eventually("the server buries the deleted chat", || {
        env.mirror(gone).is_none() && mirrors::is_deleted(&env.db(), gone).unwrap_or(false)
    })
    .await;
    // The Phone pairs with the server, and the user lets it in on the Mac.
    let phone = device("test phone").await;
    phone.core.pair(&env.pairing_link()).await.expect("pair");
    approving::let_in(&mac.core, &phone.core).await;
    // Its app quits. The core itself is kept, as in a process that is
    // slow to exit: it must stop answering anyway.
    mac.core.shutdown().await;

    // The Phone gets the Mac's chat from the server.
    eventually("the project reaches the phone", || {
        phone
            .core
            .store()
            .read(|conn| ops::get_project(conn, p))
            .ok()
            .flatten()
            .is_some()
    })
    .await;
    phone.core.pull_mirrors().await.expect("pull");
    eventually("the phone mirrors the Mac's chat", || {
        phone.mirror(kept).is_some_and(|m| m.head.rows >= 2)
    })
    .await;
    let mirror = phone.mirror(kept).expect("mirror");
    assert_eq!(
        mirror.head.owner_name, "test mac",
        "the owner, not the server"
    );
    assert!(
        phone.mirror(gone).is_none(),
        "the deleted chat never arrives"
    );
    assert!(phone.buried(gone), "and can't arrive later");

    // The owner is gone: the Phone continues the chat.
    let new: ChatId = phone
        .core
        .continue_from_mirror(&kept.to_string())
        .await
        .expect("continue")
        .parse()
        .expect("id");
    let note = phone
        .core
        .store()
        .read(|conn| moves::catch_up(conn, new))
        .expect("read")
        .expect("note");
    assert!(note.contains("continues “Rome” from test mac"), "{note}");
    assert!(note.contains("Day one: the museum"), "{note}");
    assert!(
        phone
            .core
            .store()
            .read(|conn| chats::get(conn, new))
            .expect("read")
            .is_some()
    );
    eventually("the server learns the link", || {
        mirrors::continued_as(&env.db(), kept)
            .map(|links| links.iter().any(|(chat, _)| *chat == new))
            .unwrap_or(false)
    })
    .await;

    // Transcripts never reach the server's log.
    let log = server.log();
    assert!(!log.contains("Day one"), "{log}");
}

/// A removed Mac, then a removed server, come back with new keys (D11):
/// pairing again is enough on the Mac, `pair --new-key` on the server
/// whether it heard of its removal or not (plain `pair` after it heard:
/// `rejoin::a_removed_server_takes_a_new_key_only_once_it_heard`), and each
/// one's copies keep updating on the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removed_devices_pair_again_with_a_new_key() {
    let env = Env::new();
    let server = env.start();
    let mac = device("test mac").await;
    let first = mac.core.pair(&env.pairing_link()).await.expect("pair");
    let mac_key = mac.core.device_id().expect("id");
    let project = mac.core.create_project("Trips").await.expect("project").id;
    let p: ProjectId = project.parse().expect("project id");
    eventually("the project reaches the server", || {
        ops::get_project(&env.db(), p).ok().flatten().is_some()
    })
    .await;
    let folder = mac.dir.path().join("trips");
    std::fs::create_dir_all(&folder).expect("dir");
    mac.core
        .set_project_folder(&project, Some(folder.to_string_lossy().into()))
        .await
        .expect("folder");
    let chat: ChatId = chat_on(&mac, &project, "Rome").await.parse().expect("id");
    let from = |owner: &str| {
        env.mirror(chat)
            .is_some_and(|m| m.head.owner == owner && m.head.rows >= 2)
    };
    eventually("the server mirrors the chat", || from(&mac_key)).await;

    // The server removes the Mac, which can't know; it pairs again.
    let out = env
        .command()
        .args(["unpair", &mac_key])
        .output()
        .expect("unpair");
    assert!(out.status.success());
    mac.core
        .pair(&env.pairing_link())
        .await
        .expect("pair again");
    let mac_new = mac.core.device_id().expect("id");
    assert_ne!(mac_new, mac_key);
    eventually("the copy follows the new key", || from(&mac_new)).await;

    // The Mac removes the server, which may or may not hear of it: asked
    // for a new key, it makes one.
    mac.core.unpair(&first).await.expect("unpair");
    let link = env.pairing_link_with(&["--new-key"]);
    let second = mac.core.pair(&link).await.expect("pair the new key");
    assert_ne!(second, first);
    let more: ChatId = chat_on(&mac, &project, "Naples").await.parse().expect("id");
    eventually("the server's copies go on", || env.mirror(more).is_some()).await;

    // The key file holds the new key alone, for the server's user only,
    // and it's the one it starts with.
    {
        use std::os::unix::fs::PermissionsExt;
        let secrets = env.root.path().join("state/secrets");
        for file in std::fs::read_dir(secrets).expect("secrets") {
            let mode = file.expect("file").metadata().expect("mode").permissions();
            assert_eq!(mode.mode() & 0o777, 0o600);
        }
    }
    // The server saves who it's paired with every now and then.
    eventually("the new pairing is saved", || {
        std::fs::read_to_string(env.root.path().join("state/peers.json"))
            .is_ok_and(|peers| peers.contains(&mac_new))
    })
    .await;
    drop(server);
    // Killed, it left its socket behind; the next one's is waited for.
    let _ = std::fs::remove_file(env.root.path().join("state/control.sock"));
    let _server = env.start();
    let later = PairingLink::parse(&env.pairing_link()).expect("link");
    assert_eq!(later.listener.to_hex(), second);
}

/// Another writer of the file of paired devices can land last with an
/// outdated list: the server's next save puts right what a restart would
/// load, for a pairing that went missing and for one from before a new key.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_outdated_list_of_paired_devices_is_put_right() {
    let env = Env::new();
    let _server = env.start();
    let mac = device("test mac").await;
    mac.core.pair(&env.pairing_link()).await.expect("pair");
    let mac_key = mac.core.device_id().expect("id");
    let file = env.root.path().join("state/peers.json");
    let pinned = || aitvaras_peer::Peers::load(&file).pinned;
    eventually("the pairing is saved", || pinned() == [mac_key.clone()]).await;
    let before = std::fs::read(&file).expect("peers");

    std::fs::write(&file, r#"{"pinned":[]}"#).expect("write");
    eventually("the lost pairing is back", || pinned() == [mac_key.clone()]).await;

    env.pairing_link_with(&["--new-key"]);
    eventually("the new key has no pairings", || pinned().is_empty()).await;
    std::fs::write(&file, before).expect("write");
    eventually("the old key's pairing is gone again", || {
        pinned().is_empty()
    })
    .await;
}

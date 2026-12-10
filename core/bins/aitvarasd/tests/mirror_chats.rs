//! #161 end to end: mirrors through `aitvarasd` as a real process over real
//! QUIC. A headless "Mac" and a headless "Phone" are each paired with the
//! server only, never with each other, and are never online together. The
//! Mac's chat reaches the Phone through the server, a deletion follows the
//! same way, and the Phone continues the chat while its owner is gone.

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aitvaras_agents::{Agent, AgentEvent, AgentKind, Role, SessionStart};
use aitvaras_mesh::{
    DeviceIdentity, MemorySecretStore, PairingLink, QuicConfig, QuicMesh, TrustStore,
};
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
        let out = self.command().arg("pair").output().expect("pair");
        let text = String::from_utf8_lossy(&out.stdout);
        let line = text
            .lines()
            .find(|l| l.starts_with("aitvaras"))
            .unwrap_or_else(|| panic!("no link in {text}"));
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
    let identity = DeviceIdentity::load_or_create(&MemorySecretStore::new()).expect("identity");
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
        peers_file: dir.path().join("peers.json"),
        info: Arc::new(Info(name)),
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
    // Its app quits. The core itself is kept, as in a process that is
    // slow to exit: it must stop answering anyway.
    mac.core.shutdown().await;

    // The Phone pairs afterwards and gets the Mac's chat from the server.
    let phone = device("test phone").await;
    phone.core.pair(&env.pairing_link()).await.expect("pair");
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

//! #162 end to end: chats move from a headless "Mac" core to `aitvarasd`
//! as a real process over real QUIC, once per storage mode. The Mac's
//! agent is a fake; the server never starts one (no message is sent after
//! the Move), so what's checked is the handover: the server owns the chat
//! with its transcript and a catch-up note, the Mac doesn't, and the files
//! arrived as the storage mode says.

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aitvaras_agents::{Agent, AgentEvent, AgentKind, Role, SessionStart};
use aitvaras_mesh::{
    DeviceIdentity, MemorySecretStore, PairingLink, QuicConfig, QuicMesh, TrustStore,
};
use aitvaras_model::{ChatId, NoNotifier, ProjectId};
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::project_code::{self, CodeState};
use aitvaras_store::{chats, moves, ops};
use aitvaras_testkit::{FakeAgent, SequentialIds};
use aitvaras_viewmodels::{
    AgentSource, ChatAgent, ChatMode, CommandRow, CommandStart, CommandState, CommandStop,
    CommandsListener, Core, CoreConfig, CoreError, MeshSetup, MoveOptions, MoveStarted,
    ProjectStorage, RemoteDevice, RunCommand, TerminalInput, TerminalKey, TerminalListener,
    TerminalPatch,
};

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

    fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    /// With the umask of its service.
    fn command(&self) -> Command {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "umask 077; exec \"$0\" \"$@\"", BIN]);
        cmd.env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/local/bin")
            .env("HOME", self.home())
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

    /// The chat's catch-up note on the server, once it owns the chat.
    fn owned_catch_up(&self, chat: &str) -> Option<String> {
        let id: ChatId = chat.parse().expect("chat id");
        let db = self.db();
        chats::get(&db, id).ok().flatten()?;
        moves::catch_up(&db, id).ok().flatten()
    }

    fn transcript_rows(&self, chat: &str) -> i64 {
        let id: ChatId = chat.parse().expect("chat id");
        self.db()
            .query_row(
                "SELECT COUNT(*) FROM transcript WHERE chat = ?1",
                [id.0.as_bytes().to_vec()],
                |row| row.get(0),
            )
            .expect("rows")
    }

    fn storage(&self, project: &str) -> Option<aitvaras_model::StorageMode> {
        let id: ProjectId = project.parse().expect("project id");
        ops::project_settings(&self.db(), id)
            .ok()
            .map(|s| s.storage)
    }
}

#[derive(Debug)]
struct MacInfo;

impl PeerHost for MacInfo {
    fn app_version(&self) -> String {
        aitvarasd::VERSION.to_owned()
    }
    fn status(&self) -> StatusReport {
        StatusReport {
            name: "test mac".into(),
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

async fn mac() -> Mac {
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
        info: Arc::new(MacInfo),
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

/// Pairs the Mac with the server and creates a project both have.
async fn paired(env: &Env, mac: &Mac) -> (String, RemoteDevice, String) {
    let device = mac.core.pair(&env.pairing_link()).await.expect("pair");
    let remote = mac.core.on(&device).expect("remote");
    let me = mac.core.device_id().expect("id");
    remote.set_access(&me, true).await.expect("allow");
    mac.core
        .set_device_access(&device, true, None)
        .await
        .expect("allow");
    let project = mac.core.create_project("Site").await.expect("project").id;
    let id: ProjectId = project.parse().expect("project id");
    eventually("the project reaches the server", || {
        ops::get_project(&env.db(), id).ok().flatten().is_some()
    })
    .await;
    (device, remote, project)
}

/// Sets the storage mode on the Mac and waits until the server has it.
async fn storage(env: &Env, mac: &Mac, project: &str, storage: ProjectStorage) {
    mac.core
        .set_project_storage(project, storage.clone())
        .await
        .expect("storage");
    let wanted: aitvaras_model::StorageMode = storage.into();
    eventually("the storage mode reaches the server", || {
        env.storage(project).as_ref() == Some(&wanted)
    })
    .await;
}

/// A finished chat on the Mac, in `project`.
async fn chat_on(mac: &Mac, project: &str) -> String {
    chat_with(mac, project, "Done: fixed").await
}

/// The same with an agent that says `answer`.
async fn chat_with(mac: &Mac, project: &str, answer: &str) -> String {
    let before = mac.launcher.0.lock().expect("lock").len();
    let chat = mac
        .core
        .start_chat_in_mode(project, ChatAgent::ClaudeCode, "Fix it", ChatMode::Ask)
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
        text: answer.into(),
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

fn mac_has(mac: &Mac, chat: &str) -> bool {
    let id: ChatId = chat.parse().expect("chat id");
    mac.core
        .store()
        .read(|conn| chats::get(conn, id))
        .expect("read")
        .is_some()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

async fn moved(env: &Env, mac: &Mac, chat: &str, device: &str) -> String {
    let started = mac
        .core
        .move_chat(chat, device, MoveOptions::default())
        .await
        .expect("move");
    assert_eq!(started, MoveStarted::Moved);
    eventually("the server owns the chat", || {
        env.owned_catch_up(chat).is_some()
    })
    .await;
    assert!(!mac_has(mac, chat), "the Mac still has the chat");
    assert!(env.transcript_rows(chat) >= 2, "the transcript moved");
    env.owned_catch_up(chat).expect("catch-up")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_linked_folder_chat_moves_to_the_server() {
    let env = Env::new();
    let _server = env.start();
    let mac = mac().await;
    let (device, remote, project) = paired(&env, &mac).await;
    storage(&env, &mac, &project, ProjectStorage::LinkedFolder).await;

    let here = mac.dir.path().join("site");
    let there = env.home().join("site");
    for dir in [&here, &there] {
        std::fs::create_dir_all(dir).expect("dir");
    }
    std::fs::write(here.join("index.html"), "<h1>hi</h1>\n").expect("write");
    // The same file, same time, on both: a synced folder.
    let status = Command::new("cp")
        .args(["-p"])
        .arg(here.join("index.html"))
        .arg(there.join("index.html"))
        .status()
        .expect("cp");
    assert!(status.success());
    mac.core
        .set_project_folder(&project, Some(here.to_string_lossy().into()))
        .await
        .expect("folder");
    remote
        .set_project_folder(&project, Some(there.to_string_lossy().into()))
        .await
        .expect("server folder");

    let chat = chat_on(&mac, &project).await;
    let preview = mac
        .core
        .preview_move(&chat, &device, None)
        .await
        .expect("preview");
    assert_eq!(preview.refused, None);
    assert!(
        preview.differences.as_ref().is_none_or(|d| d.is_empty()),
        "{preview:?}"
    );
    let note = moved(&env, &mac, &chat, &device).await;
    assert!(note.contains("moved from test mac"), "{note}");
    assert!(
        note.contains("Done: fixed"),
        "the summary carries the conversation: {note}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_git_chat_moves_with_its_branch_and_changes() {
    let env = Env::new();
    let _server = env.start();
    let mac = mac().await;
    let (device, remote, project) = paired(&env, &mac).await;
    storage(&env, &mac, &project, ProjectStorage::Git).await;

    let repo = mac.dir.path().join("repo");
    std::fs::create_dir_all(&repo).expect("dir");
    git(&repo, &["init", "-q", "-b", "feature"]);
    std::fs::write(repo.join("app.txt"), "v1\n").expect("write");
    std::fs::write(repo.join(".gitignore"), ".env\n").expect("write");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    std::fs::write(repo.join("app.txt"), "v2\n").expect("write");
    std::fs::write(repo.join("notes.md"), "todo\n").expect("write");
    std::fs::write(repo.join(".env"), "SECRET=1\n").expect("write");
    mac.core
        .set_project_folder(&project, Some(repo.to_string_lossy().into()))
        .await
        .expect("folder");
    let target = env.home().join("repo");
    std::fs::create_dir_all(&target).expect("dir");
    remote
        .set_project_folder(&project, Some(target.to_string_lossy().into()))
        .await
        .expect("server folder");

    // The server gets the code from the Mac by itself; a Move waits for it.
    eventually("the code is on the server", || {
        let id: ProjectId = project.parse().expect("project id");
        let code = project_code::get(&env.db(), id).ok().flatten();
        code.is_some_and(|code| code.state == CodeState::Ready) && target.join("app.txt").exists()
    })
    .await;
    assert!(!target.join("notes.md").exists(), "only what is committed");

    let chat = chat_on(&mac, &project).await;
    let note = moved(&env, &mac, &chat, &device).await;
    assert!(note.contains("feature"), "{note}");
    assert!(note.contains(".env"), "the ignored file is named: {note}");
    assert_eq!(git(&target, &["branch", "--show-current"]), "feature");
    assert_eq!(
        std::fs::read_to_string(target.join("app.txt")).expect("app"),
        "v2\n"
    );
    assert_eq!(
        std::fs::read_to_string(target.join("notes.md")).expect("notes"),
        "todo\n"
    );
    assert!(!target.join(".env").exists(), "ignored files stay behind");
    // The WIP is uncommitted again on the server, as it was on the Mac.
    assert_eq!(git(&target, &["log", "-1", "--format=%s"]), "first");
}

/// "Lives on one device" means no Move (#162): the chat stays, usable, and
/// chats there can't start anywhere else either.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_one_device_chat_never_moves() {
    let env = Env::new();
    let _server = env.start();
    let mac = mac().await;
    let (device, remote, project) = paired(&env, &mac).await;
    let here = mac.dir.path().join("only");
    std::fs::create_dir_all(&here).expect("dir");
    mac.core
        .set_project_folder(&project, Some(here.to_string_lossy().into()))
        .await
        .expect("folder");
    let there = env.home().join("only");
    std::fs::create_dir_all(&there).expect("dir");
    remote
        .set_project_folder(&project, Some(there.to_string_lossy().into()))
        .await
        .expect("server folder");
    let chat = chat_on(&mac, &project).await;

    let mac_id = mac.core.device_id().expect("mac id");
    storage(
        &env,
        &mac,
        &project,
        ProjectStorage::OneDevice { device: mac_id },
    )
    .await;
    let preview = mac
        .core
        .preview_move(&chat, &device, None)
        .await
        .expect("preview");
    assert!(preview.refused.is_some(), "{preview:?}");
    mac.core
        .move_chat(&chat, &device, MoveOptions::default())
        .await
        .expect_err("refused");
    assert!(mac_has(&mac, &chat));
    assert!(env.owned_catch_up(&chat).is_none());
    // Still the Mac's, and it still takes messages.
    mac.core
        .send_message(&chat, "And the footer")
        .await
        .expect("send");
    let agent = mac
        .launcher
        .0
        .lock()
        .expect("lock")
        .last()
        .cloned()
        .expect("agent");
    agent.end_turn();
    let id: ChatId = chat.parse().expect("chat id");
    eventually("the second turn ends", || {
        mac.core
            .store()
            .read(|conn| chats::get(conn, id))
            .ok()
            .flatten()
            .is_some_and(|c| c.status == chats::ChatStatus::Idle)
    })
    .await;

    // With the server as the device, new chats can't start on the Mac.
    storage(
        &env,
        &mac,
        &project,
        ProjectStorage::OneDevice {
            device: device.clone(),
        },
    )
    .await;
    mac.core
        .start_chat_in_mode(&project, ChatAgent::ClaudeCode, "Hi", ChatMode::Ask)
        .await
        .expect_err("runs only on the server");
    // Nor does the Mac's existing chat run here any more: its files are
    // the server's now.
    let refused = mac
        .core
        .send_message(&chat, "One more")
        .await
        .expect_err("the files are on the server");
    assert!(refused.to_string().contains("another device"), "{refused}");
}

/// What the Mac's terminal gets from the server.
#[derive(Default)]
struct Terminal {
    rows: Mutex<Vec<CommandRow>>,
    text: Mutex<String>,
}

impl CommandsListener for Terminal {
    fn on_commands(&self, commands: Vec<CommandRow>) {
        *self.rows.lock().expect("rows") = commands;
    }
}

impl TerminalListener for Terminal {
    fn on_patches(&self, patches: Vec<TerminalPatch>) {
        let mut text = self.text.lock().expect("text");
        for patch in patches {
            if let TerminalPatch::Reset { lines, .. } | TerminalPatch::Lines { lines, .. } = patch {
                for line in lines {
                    text.extend(line.spans.iter().map(|span| span.text.as_str()));
                    text.push('\n');
                }
            }
        }
    }
}

impl Terminal {
    fn state(&self) -> Option<CommandState> {
        let rows = self.rows.lock().expect("rows");
        rows.last().map(|row| row.state)
    }

    fn has(&self, needle: &str) -> bool {
        self.text.lock().expect("text").contains(needle)
    }
}

/// D43: the command an agent suggested runs where the chat is, in a real
/// terminal of the server's own system, and only for a device that may use
/// the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_suggested_command_runs_on_the_server_that_has_the_chat() {
    const ASKS: &str = "printf 'Name? '; read name; echo \"Hello $name from $(basename \"$PWD\")\"";
    const LONG: &str = "sleep 300";
    // The user's own rights: `sudo` works, and others can read new files.
    const RIGHTS: &str = "umask; grep NoNewPrivs: /proc/self/status; echo looked";
    let env = Env::new();
    let server = env.start();
    let mac = mac().await;
    let (device, remote, project) = paired(&env, &mac).await;
    storage(&env, &mac, &project, ProjectStorage::LinkedFolder).await;
    let (here, there) = (mac.dir.path().join("site"), env.home().join("site"));
    for dir in [&here, &there] {
        std::fs::create_dir_all(dir).expect("dir");
    }
    let path = |dir: &Path| Some(dir.to_string_lossy().into_owned());
    mac.core
        .set_project_folder(&project, path(&here))
        .await
        .expect("folder");
    remote
        .set_project_folder(&project, path(&there))
        .await
        .expect("server folder");
    let answer = format!(
        "Run this:\n\n```bash\n{ASKS}\n```\n\n```bash\n{LONG}\n```\n\n```bash\n{RIGHTS}\n```\n"
    );
    let chat = chat_with(&mac, &project, &answer).await;
    moved(&env, &mac, &chat, &device).await;

    let click = |n: u8, command: &str| RunCommand {
        chat: chat.clone(),
        seq: 2,
        command: command.into(),
        click: format!("00000000-0000-4000-8000-0000000000{n:02}"),
        confirmed: false,
        columns: 60,
        rows: 20,
    };
    let terminal = Arc::new(Terminal::default());
    let _list = remote.subscribe_commands(terminal.clone());
    let CommandStart::Runs { run } = remote.run_command(click(1, ASKS)).await.expect("run") else {
        panic!("it asked")
    };
    let _output = remote
        .subscribe_command_output(&run, terminal.clone())
        .expect("output");
    let asked = tokio::time::timeout(WAIT, async {
        while !terminal.has("Name?") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    if asked.await.is_err() {
        panic!("no question: {:?} {:?}", terminal.state(), terminal.text);
    }
    for input in [
        TerminalInput::Text {
            text: "Alex".into(),
        },
        TerminalInput::Key {
            key: TerminalKey::Enter,
        },
    ] {
        remote.type_into_command(&run, input).expect("type");
    }
    eventually("its answer", || terminal.has("Hello Alex from site")).await;
    eventually("its end", || {
        terminal.state() == Some(CommandState::Ended { code: Some(0) })
    })
    .await;

    // It looks outside the project's folder.
    let mut sure = click(5, RIGHTS);
    sure.confirmed = true;
    let start = remote.run_command(sure).await.expect("run");
    let CommandStart::Runs { run } = start else {
        panic!("it asked: {start:?}")
    };
    let rights = Arc::new(Terminal::default());
    let _rights = remote
        .subscribe_command_output(&run, rights.clone())
        .expect("output");
    eventually("its rights", || rights.has("looked")).await;
    if cfg!(target_os = "linux") {
        // Not its service's (`Env::command`).
        assert!(rights.has("022"), "{:?}", rights.text);
        assert!(
            rights.has("NoNewPrivs:\t0") || rights.has("NoNewPrivs:     0"),
            "{:?}",
            rights.text
        );
        // The server itself, and with it everything else it starts.
        let status = std::fs::read_to_string(format!("/proc/{}/status", server.child.id()));
        assert!(status.expect("status").contains("NoNewPrivs:\t1"));
    }

    // Stop ends one that would run on.
    let CommandStart::Runs { run } = remote.run_command(click(2, LONG)).await.expect("run") else {
        panic!("it asked")
    };
    let stop = remote.stop_command(&run).await.expect("stop");
    assert_eq!(stop, CommandStop::Asked);
    eventually("stopped", || {
        terminal.state() == Some(CommandState::StoppedByUser)
    })
    .await;

    // A command no answer has, and a Mac that may not use the server.
    let other = remote.run_command(click(3, "id")).await;
    assert!(other.is_err(), "{other:?}");
    let me = mac.core.device_id().expect("id");
    remote.set_access(&me, false).await.expect("take back");
    let refused = remote.run_command(click(4, LONG)).await;
    assert!(
        matches!(refused, Err(CoreError::NotAllowed { .. })),
        "{refused:?}"
    );
}

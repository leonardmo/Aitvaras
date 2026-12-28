//! #146 end to end: `aitvarasd` as a real process, a headless "Mac" core
//! over real QUIC. The Mac pairs, sees the server's Devices page and
//! chats, picks a folder there, and signs a CLI in without typing on the
//! server: the card is approved from the Mac, the browser's callback is
//! relayed by the Mac, and the code never shows up in the server's log.

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aitvaras_mesh::{
    DeviceIdentity, MemorySecretStore, PairingLink, QuicConfig, QuicMesh, TrustStore,
};
use aitvaras_model::NoNotifier;
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_viewmodels::{
    AgentSource, ApprovalCardView, ApprovalsListener, ApprovalsPatch, Core, CoreConfig,
    DeviceDetails, DeviceListener, DevicePatch, LoginStage, MeshSetup, SignInCli, SignInState,
};

const BIN: &str = env!("CARGO_BIN_EXE_aitvarasd");
const WAIT: Duration = Duration::from_secs(20);

/// Answers like Claude Code: `--version`, `auth status --json`, and an
/// `auth login` that hands a callback link to `BROWSER`, then waits until
/// the test's stand-in for its callback port marks it signed in.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
case "$1 $2" in
  "--version ") echo "2.1.400 (Claude Code)"; exit 0 ;;
  "auth status")
    [ -f "$HOME/signed-in" ] && { echo '{"loggedIn":true,"authMethod":"claude.ai"}'; exit 0; }
    echo '{"loggedIn":false}'; exit 1 ;;
  "auth login")
    echo "If the browser didn't open, visit:"
    echo "https://claude.invalid/oauth/authorize?paste"
    PORT=$(cat "$HOME/fake-port")
    "$BROWSER" "https://claude.invalid/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A${PORT}%2Fcallback&state=st4te"
    while [ ! -f "$HOME/signed-in" ]; do sleep 0.05; done
    exit 0 ;;
esac
exit 2
"#;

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
        let bin = root.path().join("home/bin");
        std::fs::create_dir_all(&bin).expect("dir");
        let claude = bin.join("claude");
        std::fs::write(&claude, FAKE_CLAUDE).expect("write");
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        Env { root }
    }

    fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(BIN);
        cmd.env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.home().join("bin").display()),
            )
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

async fn mac(dir: &Path) -> Arc<Core> {
    let mut config = CoreConfig::new(dir.join("core.sqlite"));
    config.agents = AgentSource::Disabled;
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
        peers_file: dir.join("peers.json"),
        info: Arc::new(MacInfo),
        role: aitvaras_viewmodels::DeviceRole::Screen,
        serve_screens: false,
    })
    .expect("attach");
    core
}

struct Feed<T>(Arc<Mutex<T>>, tokio::sync::mpsc::UnboundedSender<()>);

impl DeviceListener for Feed<Option<DeviceDetails>> {
    fn on_patches(&self, patches: Vec<DevicePatch>) {
        for DevicePatch::Reset { details } in patches {
            *self.0.lock().expect("lock") = Some(details);
        }
        let _ = self.1.send(());
    }
}

impl ApprovalsListener for Feed<Vec<ApprovalCardView>> {
    fn on_patches(&self, patches: Vec<ApprovalsPatch>) {
        let mut cards = self.0.lock().expect("lock");
        for patch in patches {
            match patch {
                ApprovalsPatch::Reset { cards: all } => *cards = all,
                ApprovalsPatch::Insert { index, card } => cards.insert(index as usize, card),
                ApprovalsPatch::Remove { index } => {
                    cards.remove(index as usize);
                }
                ApprovalsPatch::Update { index, card } => cards[index as usize] = card,
            }
        }
        let _ = self.1.send(());
    }
}

async fn until(rx: &mut tokio::sync::mpsc::UnboundedReceiver<()>, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !done() {
        tokio::time::timeout_at(deadline, rx.recv())
            .await
            .expect("timed out")
            .expect("open");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_mac_signs_claude_code_in_on_the_server_without_typing_there() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let env = Env::new();
    // The CLI's callback port on the server (this test plays the CLI's
    // listener; the fake CLI signs in once it got the callback).
    let cli = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind");
    let cli_port = cli.local_addr().expect("addr").port();
    std::fs::write(env.home().join("fake-port"), cli_port.to_string()).expect("port");
    let signed_in = env.home().join("signed-in");
    let cli_task = tokio::spawn(async move {
        let (mut stream, _) = cli.accept().await.expect("accept");
        let mut buf = vec![0u8; 4096];
        let n = stream.read(&mut buf).await.expect("read");
        stream
            .write_all(b"HTTP/1.1 302 Found\r\nLocation: https://claude.invalid/ok\r\n\r\n")
            .await
            .expect("write");
        std::fs::write(&signed_in, "").expect("mark");
        String::from_utf8_lossy(&buf[..n]).into_owned()
    });

    let server = env.start();
    let dir = tempfile::tempdir().expect("dir");
    let core = mac(dir.path()).await;
    let device = core.pair(&env.pairing_link()).await.expect("pair");
    let remote = core.on(&device).expect("remote");
    let me = core.device_id().expect("id");
    remote.set_access(&me, true).await.expect("allow");

    // The server's own page, through the screen protocol.
    let details = Arc::new(Mutex::new(None::<DeviceDetails>));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let _page = remote.subscribe_device(Arc::new(Feed(details.clone(), tx)));
    until(&mut rx, || {
        details.lock().expect("lock").as_ref().is_some_and(|d| {
            d.clis
                .iter()
                .any(|c| c.cli == SignInCli::ClaudeCode && c.state == SignInState::SignedOut)
        })
    })
    .await;

    // The folder picker browses the server's home.
    let listing = remote.list_folder(None, false).await.expect("list");
    assert_eq!(
        Path::new(&listing.path),
        env.home().canonicalize().expect("home")
    );
    assert!(listing.folders.iter().any(|f| f.name == "bin"));

    // Sign in: a card on the server, approved from the Mac.
    let cards = Arc::new(Mutex::new(Vec::new()));
    let (ctx, mut crx) = tokio::sync::mpsc::unbounded_channel();
    let _cards = remote.subscribe_approvals(Arc::new(Feed(cards.clone(), ctx)));
    let request = remote
        .start_login(SignInCli::ClaudeCode, None)
        .await
        .expect("start");
    until(&mut crx, || {
        cards
            .lock()
            .expect("lock")
            .iter()
            .any(|c| c.id == request.card)
    })
    .await;
    remote.approve(&request.card, false).await.expect("approve");
    until(&mut rx, || {
        details.lock().expect("lock").as_ref().is_some_and(|d| {
            d.logins.iter().any(|l| {
                l.id == request.login && l.stage == LoginStage::Waiting && l.relays_callback
            })
        })
    })
    .await;

    // The browser on the Mac comes back to localhost; the Mac relays it.
    let mac_port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port();
    remote
        .relay_login(&request.login, mac_port)
        .await
        .expect("relay");
    let mut browser = tokio::net::TcpStream::connect(("127.0.0.1", mac_port))
        .await
        .expect("browser");
    browser
        .write_all(
            b"GET /callback?code=c0de-of-this-test&state=st4te HTTP/1.1\r\nHost: localhost\r\n\r\n",
        )
        .await
        .expect("get");
    let mut page = String::new();
    browser.read_to_string(&mut page).await.expect("page");
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    let relayed = cli_task.await.expect("cli");
    assert!(relayed.starts_with("GET /callback?code=c0de-of-this-test&state=st4te "));

    until(&mut rx, || {
        details.lock().expect("lock").as_ref().is_some_and(|d| {
            d.clis
                .iter()
                .any(|c| c.cli == SignInCli::ClaudeCode && c.state == SignInState::SignedIn)
        })
    })
    .await;

    // Nothing in the server's log carries the code, the state or the link.
    std::thread::sleep(Duration::from_millis(200));
    let log = server.log();
    for secret in [
        "c0de-of-this-test",
        "st4te",
        "redirect_uri",
        "claude.invalid",
    ] {
        assert!(!log.contains(secret), "{secret} in the server log:\n{log}");
    }
}

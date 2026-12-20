//! #159 end to end: a mesh of more than two devices, with two `aitvarasd`
//! processes over real QUIC and headless devices in this process.
//!
//! - **Pairing through any device.** A Mac pairs with two servers that
//!   never pair with each other; each server learns the other's key and
//!   addresses from the replicated list of devices and reaches it directly.
//! - **No single server.** With one server down, the Mac and the other one
//!   keep syncing; the first converges when it's back, from the other
//!   server alone.
//! - **Removal everywhere.** A phone pairs with one server only and still
//!   reaches the other directly. Removed on that other server, it's
//!   refused by both.

#[path = "../../../crates/aitvaras-viewmodels/tests/approving/mod.rs"]
mod approving;
#[path = "../../../crates/aitvaras-mesh/tests/two_process/refusal.rs"]
mod refusal;

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aitvaras_mesh::{
    DeviceId, DeviceIdentity, FileSecretStore, MemorySecretStore, Mesh, PairingLink, QuicConfig,
    QuicMesh, TrustStore,
};
use aitvaras_model::NoNotifier;
use aitvaras_peer::{PeerClient, PeerHost, ProtocolError, StatusReport};
use aitvaras_store::devices::{self, Standing};
use aitvaras_store::ops::list_projects;
use aitvaras_viewmodels::{Core, CoreConfig, MeshSetup};

const BIN: &str = env!("CARGO_BIN_EXE_aitvarasd");
const WAIT: Duration = Duration::from_secs(20);
/// Long enough for a sync that waits out the offline backoff (10 s), well
/// inside the test's time limit (60 s).
const CONVERGE: Duration = Duration::from_secs(40);
const DEADLINE: Duration = Duration::from_secs(5);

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

    fn terminate(mut self) {
        let pid = self.child.id().to_string();
        let ok = Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .expect("kill");
        assert!(ok.success());
        let deadline = Instant::now() + WAIT;
        while self.child.try_wait().expect("wait").is_none() {
            assert!(Instant::now() < deadline, "server did not exit");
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
            // Reachable on loopback only ("Reachable on", D9): the servers
            // reach each other at what they record, whatever this host's
            // networks are.
            .env("AITVARASD_LISTEN", "127.0.0.1")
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

    fn cli(&self, args: &[&str]) -> String {
        let out = self.command().args(args).output().expect("run cli");
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "{text}");
        text
    }

    /// A pairing link aimed at loopback, as the user would paste it.
    fn pairing_link(&self) -> PairingLink {
        self.pairing_link_with(&[])
    }

    /// The same, with more options for `aitvarasd pair`.
    fn pairing_link_with(&self, options: &[&str]) -> PairingLink {
        let mut args = vec!["pair"];
        args.extend_from_slice(options);
        let text = self.cli(&args);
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
        link
    }

    /// The server's database, read beside the running process.
    fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open_with_flags(
            self.root.path().join("state/aitvaras.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("db")
    }

    fn knows(&self, device: &DeviceId) -> bool {
        let db = self.db();
        let hex = device.to_hex();
        devices::paired(&db).is_ok_and(|p| p.contains(&hex))
            && devices::addresses(&db, &hex).is_ok_and(|a| !a.is_empty())
    }

    fn has_project(&self, name: &str) -> bool {
        list_projects(&self.db()).is_ok_and(|p| p.iter().any(|p| p.name == name))
    }

    fn standing(&self, device: &DeviceId) -> Standing {
        devices::standing(&self.db(), &device.to_hex()).expect("standing")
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

/// A device that only connects out, like the Mac with a server or a
/// phone: the full core over real QUIC.
struct Device {
    core: Arc<Core>,
    mesh: QuicMesh,
    keys: Arc<MemorySecretStore>,
    dir: Arc<tempfile::TempDir>,
}

impl Device {
    async fn new(name: &'static str) -> Self {
        let dir = Arc::new(tempfile::tempdir().expect("dir"));
        Self::start(name, Arc::new(MemorySecretStore::new()), dir).await
    }

    async fn start(
        name: &'static str,
        keys: Arc<MemorySecretStore>,
        dir: Arc<tempfile::TempDir>,
    ) -> Self {
        Self::with_mesh(
            name,
            keys,
            dir,
            QuicConfig::outgoing_only(([127, 0, 0, 1], 0).into()),
        )
        .await
    }

    async fn with_mesh(
        name: &'static str,
        keys: Arc<MemorySecretStore>,
        dir: Arc<tempfile::TempDir>,
        network: QuicConfig,
    ) -> Self {
        let config = CoreConfig::new(dir.path().join("core.sqlite"));
        let core = Core::open(config, Arc::new(NoNotifier))
            .await
            .expect("core");
        let peers_file = dir.path().join("peers.json");
        let identity = core
            .device_identity(keys.clone(), &peers_file)
            .await
            .expect("identity");
        let (mesh, inbox) = QuicMesh::start(identity, TrustStore::new(), network)
            .await
            .expect("mesh");
        core.attach_mesh(MeshSetup {
            network: Arc::new(mesh.clone()),
            inbox,
            peers_file,
            info: Arc::new(Info(name)),
            role: aitvaras_viewmodels::DeviceRole::Screen,
            serve_screens: false,
        })
        .expect("attach");
        Device {
            core,
            mesh,
            keys,
            dir,
        }
    }

    fn id(&self) -> DeviceId {
        self.mesh.local_id()
    }

    async fn pair(&self, link: &PairingLink) -> DeviceId {
        let id = self.core.pair(&link.encode()).await.expect("pair");
        DeviceId::from_hex(&id).expect("id")
    }

    /// Whether `to` answers this device now.
    async fn reaches(&self, to: DeviceId) -> bool {
        PeerClient::new(Arc::new(self.mesh.clone()), to, DEADLINE)
            .hello(aitvarasd::VERSION)
            .await
            .is_ok()
    }

    /// Whether `to` refuses to say anything but its version.
    async fn gets_nothing(&self, to: DeviceId) -> bool {
        let client = PeerClient::new(Arc::new(self.mesh.clone()), to, DEADLINE);
        matches!(client.status().await, Err(ProtocolError::NotAccepted))
            && matches!(
                client.sync(self.core.store()).await,
                Err(ProtocolError::NotAccepted)
            )
    }

    async fn stop(self) {
        self.core.shutdown().await;
        self.mesh.close().await;
    }
}

async fn eventually(what: &str, within: Duration, mut done: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + within;
    while !done().await {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_peers_pair_through_any_device_sync_without_one_and_remove_everywhere() {
    let (one, two) = (Env::new(), Env::new());
    let server_one = one.start();
    let server_two = two.start();

    // The Mac pairs with both servers; they never pair with each other.
    let mac = Device::new("Mac").await;
    let s1 = mac.pair(&one.pairing_link()).await;
    let s2 = mac.pair(&two.pairing_link()).await;
    eventually(
        "each server learns the other's key and addresses",
        CONVERGE,
        async || one.knows(&s2) && two.knows(&s1),
    )
    .await;
    // Only what a device recorded about itself: the Mac doesn't listen.
    assert!(
        devices::addresses(&one.db(), &mac.id().to_hex())
            .expect("addresses")
            .is_empty()
    );

    // Server one goes down. The Mac and server two keep syncing.
    server_one.terminate();
    let made = "Made while server one was down";
    mac.core
        .store()
        .write(move |ctx| ctx.create_project(made).map(drop))
        .await
        .expect("write");
    eventually("server two gets the project", CONVERGE, async || {
        two.has_project(made)
    })
    .await;
    // The Mac leaves before server one is back: only server two can bring
    // it the project.
    let (keys, dir) = (mac.keys.clone(), mac.dir.clone());
    mac.stop().await;
    let server_one = one.start();
    eventually(
        "server one converges from server two",
        CONVERGE,
        async || one.has_project(made),
    )
    .await;

    // A phone pairs with server two only. Until the user lets it in on the
    // Mac, which is off, neither server gives it anything.
    let phone = Device::new("Phone").await;
    assert_eq!(phone.pair(&two.pairing_link()).await, s2);
    assert!(phone.gets_nothing(s2).await);
    assert_eq!(two.standing(&phone.id()), Standing::Unknown);
    let mac = Device::start("Mac", keys, dir).await;
    approving::let_in(&mac.core, &phone.core).await;
    mac.stop().await;
    // It reaches server one directly: server one learned its key, the phone
    // server one's addresses.
    eventually("the phone reaches server one", CONVERGE, async || {
        phone.reaches(s1).await
    })
    .await;

    // Attack: the phone is removed on server one. Server one refuses it at
    // once, server two as soon as it hears of it, though it was the one
    // the phone paired with.
    one.cli(&["unpair", &phone.id().to_hex()]);
    assert!(!phone.reaches(s1).await, "server one still answers");
    eventually(
        "server two refuses the removed phone",
        CONVERGE,
        async || !phone.reaches(s2).await,
    )
    .await;
    assert_eq!(two.standing(&phone.id()), Standing::Removed);

    // Attack: a device that was never paired reaches neither server, even
    // when it pins their keys and knows their addresses.
    let stranger = Device::new("Stranger").await;
    for (env, id) in [(&one, s1), (&two, s2)] {
        stranger.mesh.trust().pin(id);
        let addrs = devices::addresses(&env.db(), &id.to_hex()).expect("addresses");
        assert!(!addrs.is_empty());
        stranger.mesh.set_peer_addrs(id, addrs);
        assert!(!stranger.reaches(id).await);
    }

    // The logs never carried what was synced.
    for server in [&server_one, &server_two] {
        assert!(!server.log().contains(made), "a log names the project");
    }
    phone.stop().await;
    stranger.stop().await;
}

/// Exactly three devices. Both servers pair through the screen. The
/// second is removed on the first, which never paired with it directly.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_a_server_on_another_reaches_the_device_that_paired_it() {
    let (one, two) = (Env::new(), Env::new());
    let _first = one.start();
    let second = two.start();
    // A fixed listener so both survivors can be dialed independently.
    let screen = Device::with_mesh(
        "Screen",
        Arc::default(),
        Arc::new(tempfile::tempdir().expect("dir")),
        QuicConfig::listener(([127, 0, 0, 1], 0).into()),
    )
    .await;
    let first_link = one.pairing_link();
    let s1 = screen.pair(&first_link).await;
    let s2 = screen.pair(&two.pairing_link()).await;
    eventually("servers know each other", CONVERGE, async || {
        one.knows(&s2) && two.knows(&s1)
    })
    .await;

    second.terminate();
    let project = "Offline edits";
    screen.core.create_project(project).await.expect("create");
    eventually(
        "first server syncs while second is offline",
        CONVERGE,
        async || one.has_project(project),
    )
    .await;

    one.cli(&["unpair", &s2.to_hex()]);
    assert_eq!(one.standing(&s2), Standing::Removed);
    eventually("screen cuts off the second server", CONVERGE, async || {
        screen.mesh.trust().is_removed(&s2)
    })
    .await;

    // Come back with the offline server's unchanged key and fresh QUIC
    // connections. Both survivors must refuse it in the handshake.
    let keys = FileSecretStore::new(two.root.path().join("state/secrets"));
    let identity = DeviceIdentity::load_or_create(&keys).expect("second server");
    assert_eq!(identity.id(), s2);
    refusal::refused_by(
        identity,
        &[
            (s1, first_link.addrs[0]),
            (
                screen.id(),
                screen.mesh.local_addr().expect("screen address"),
            ),
        ],
    )
    .await;
    screen.stop().await;
}

/// `aitvarasd stop-waiting` while the server itself waits for the user's
/// OK: it forgets the devices it paired with, on itself only, and records
/// no removal. Refused when it doesn't wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_server_stops_waiting_from_its_terminal() {
    let env = Env::new();
    let _server = env.start();
    let refused = env.command().arg("stop-waiting").output().expect("run");
    assert!(!refused.status.success(), "it didn't wait");

    let mac = Device::new("Mac").await;
    let first = mac.pair(&env.pairing_link()).await;
    let phone = Device::new("Phone").await;
    phone.pair(&env.pairing_link()).await;
    approving::let_in(&mac.core, &phone.core).await;
    // With a new key, paired on the Mac, it waits for the phone's OK.
    let new = mac.pair(&env.pairing_link_with(&["--new-key"])).await;
    assert_ne!(new, first);
    let status = || -> serde_json::Value {
        serde_json::from_str(&env.cli(&["status"])).expect("status json")
    };
    eventually("the server waits", CONVERGE, async || {
        status()["waits_for"] == serde_json::json!(["Phone"])
    })
    .await;
    let removals = || {
        aitvaras_store::ops::all_ops(&env.db())
            .expect("ops")
            .iter()
            .filter(|op| op.field == "revokedMs" || op.field == "removedBy")
            .count()
    };
    let before = removals();
    let out = env.cli(&["stop-waiting"]);
    assert!(out.contains("Stopped waiting"), "{out}");
    assert_eq!(removals(), before, "a removal in its log");
    assert_ne!(env.standing(&mac.id()), Standing::Removed);
    let now = status();
    assert_eq!(now["waits_for"], serde_json::json!([]), "{now}");
    let again = env.command().arg("stop-waiting").output().expect("run");
    assert!(!again.status.success(), "it doesn't wait any more");
}

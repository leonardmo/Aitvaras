//! `aitvarasd` as a real separate process (docs/TESTING.md, "End-to-end
//! mesh"): pairing from its CLI, sync between two headless peers through
//! it, pins that survive a restart, the setup probe, unpairing, and remote
//! updates with the attacks on them (unpaired and revoked keys, a replayed
//! answer, a downgrade) before a good update replaces the binary.

mod common;

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use aitvaras_mesh::{DeviceIdentity, Mesh, PairingLink, QuicConfig, QuicMesh, TrustStore};
use aitvaras_model::RandomIds;
use aitvaras_peer::{Compatibility, JoinInfo, PeerClient, ProtocolError};
use aitvaras_store::accepted::{Accepted, DeviceRole, RecordKind, Signed};
use aitvaras_store::ops::list_projects;
use aitvaras_store::{Store, StoreConfig};
use aitvaras_sync::SystemClock;
use common::*;

const BIN: &str = env!("CARGO_BIN_EXE_aitvarasd");
const WAIT: Duration = Duration::from_secs(20);
const DEADLINE: Duration = Duration::from_secs(10);

/// Kills the server if the test fails, so no process outlives the test.
struct Server {
    child: Child,
    lines: mpsc::Receiver<String>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn wait_for_line(&self, needle: &str) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) if line.contains(needle) => return line,
                Ok(_) => {}
                Err(_) => panic!("server never logged {needle:?}"),
            }
        }
    }

    fn wait_exit(&mut self) -> i32 {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait().expect("wait") {
                return status.code().unwrap_or(-1);
            }
            assert!(Instant::now() < deadline, "server did not exit");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn terminate(&mut self) -> i32 {
        let pid = self.child.id().to_string();
        let ok = Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .expect("kill");
        assert!(ok.success());
        self.wait_exit()
    }
}

struct Env {
    _root: tempfile::TempDir,
    exe: PathBuf,
    state: PathBuf,
    home: PathBuf,
    feed: FeedServer,
    key: TestKey,
}

impl Env {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().expect("dir");
        let bin = root.path().join("install/bin");
        std::fs::create_dir_all(&bin).expect("dir");
        // A copy, so an update replaces this one and not cargo's build.
        let exe = bin.join("aitvarasd");
        std::fs::copy(BIN, &exe).expect("copy");
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let home = root.path().join("home");
        std::fs::create_dir_all(&home).expect("dir");
        Env {
            state: root.path().join("state"),
            exe,
            home,
            feed: FeedServer::start(),
            key: TestKey::generate(),
            _root: root,
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.exe);
        cmd.env_clear()
            // No agent CLIs on this PATH: the probe reports them missing.
            .env("PATH", self.home.join("empty-path"))
            .env("HOME", &self.home)
            .env("AITVARASD_STATE_DIR", &self.state)
            .env("AITVARASD_TEST_UPDATE_KEY", self.key.public_base64())
            .env("AITVARASD_TEST_UPDATE_FEED", &self.feed.base);
        cmd
    }

    fn spawn(&self) -> Server {
        self.spawn_with(&[])
    }

    fn spawn_with(&self, env: &[(&str, &str)]) -> Server {
        let mut child = self
            .command()
            .envs(env.iter().copied())
            .arg("run")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn aitvarasd");
        let stderr = child.stderr.take().expect("stderr");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Server { child, lines: rx }
    }

    fn start(&self) -> Server {
        let server = self.spawn();
        server.wait_for_line("aitvarasd started");
        let socket = self.state.join("control.sock");
        let deadline = Instant::now() + WAIT;
        while !socket.exists() {
            assert!(Instant::now() < deadline, "no control socket");
            std::thread::sleep(Duration::from_millis(10));
        }
        server
    }

    fn cli(&self, args: &[&str]) -> (bool, String) {
        let out = self.command().args(args).output().expect("run cli");
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        (out.status.success(), text)
    }

    fn port(&self) -> u16 {
        std::fs::read_to_string(self.state.join("port"))
            .expect("port file")
            .trim()
            .parse()
            .expect("port")
    }

    /// Opens a pairing window through the CLI and returns its link, aimed
    /// at loopback (the link lists the machine's real interfaces).
    fn pairing_link(&self) -> PairingLink {
        let (ok, out) = self.cli(&["pair"]);
        assert!(ok, "{out}");
        let line = out
            .lines()
            .find(|l| l.starts_with("aitvaras"))
            .unwrap_or_else(|| panic!("no link in: {out}"));
        let mut link = PairingLink::parse(line).expect("link");
        link.addrs = vec![SocketAddr::from(([127, 0, 0, 1], self.port()))];
        link
    }
}

/// A headless peer in this process: its own identity, store and mesh.
struct Peer {
    _dir: tempfile::TempDir,
    store: Store,
    mesh: QuicMesh,
}

impl Peer {
    async fn new() -> Self {
        let dir = tempfile::tempdir().expect("dir");
        let store = Store::open(StoreConfig {
            path: dir.path().join("aitvaras.db"),
            clock: Arc::new(SystemClock),
            ids: Arc::new(RandomIds),
            readers: 2,
        })
        .expect("store");
        let (mesh, _rx) = QuicMesh::start(
            DeviceIdentity::generate().expect("identity"),
            TrustStore::new(),
            QuicConfig::outgoing_only(([127, 0, 0, 1], 0).into()),
        )
        .await
        .expect("mesh");
        Peer {
            _dir: dir,
            store,
            mesh,
        }
    }

    fn client(&self, link: &PairingLink) -> PeerClient {
        PeerClient::new(Arc::new(self.mesh.clone()), link.listener, DEADLINE)
    }

    /// What this device, one with a screen, tells the server.
    fn join(&self) -> JoinInfo {
        JoinInfo {
            role: DeviceRole::Screen,
            name: "Peer".into(),
            grouped: false,
            accepts: false,
            approvers: Vec::new(),
            records: Vec::new(),
            yours: Vec::new(),
            group: Vec::new(),
        }
    }

    /// Takes the server, which has no other device, into its group.
    async fn take_in(&self, server: &PeerClient, link: &PairingLink) {
        let device = |id: String, role| Accepted {
            mesh_id: id,
            role: Some(role),
            name: String::new(),
            upgraded: false,
        };
        let group = vec![
            device(self.mesh.local_id().to_hex(), DeviceRole::Screen),
            device(link.listener.to_hex(), DeviceRole::Server),
        ];
        let reply = server
            .join(JoinInfo {
                grouped: true,
                accepts: true,
                group,
                ..self.join()
            })
            .await
            .expect("join");
        assert!(reply.accepts && reply.grouped, "{reply:?}");
        // Paired isn't enough to use it (D35). As the only device with a
        // screen, this one may switch it on for itself.
        assert!(server.start_update().await.is_err());
        let allow = serde_json::json!({"type": "action", "action": {
            "type": "setAccess",
            "device": self.mesh.local_id().to_hex(),
            "allowed": true,
        }});
        let reply = server.app(allow).await.expect("allow");
        assert_eq!(reply["type"], "done", "{reply}");
    }

    /// Asks the server to be let in: until the user says yes on `approver`,
    /// it gets nothing. Then it's in.
    async fn ask(&self, server: &PeerClient, approver: (&Peer, &PeerClient)) {
        let reply = server.join(self.join()).await.expect("join");
        assert!(!reply.accepts && reply.grouped && reply.group.is_empty());
        for refused in [
            server.status().await.map(drop),
            server.sync(&self.store).await.map(drop),
            server.start_update().await.map(drop),
        ] {
            assert!(matches!(refused, Err(ProtocolError::NotAccepted)));
        }
        let (by, to_server) = approver;
        let (key, me) = (self.mesh.local_id().to_hex(), by.mesh.local_id().to_hex());
        let record = Signed::new(RecordKind::Approve, &key, DeviceRole::Screen, "", &me, 1);
        let signed = by.mesh.sign(&record.message()).expect("sign");
        let record = record.sign_with(&signed.certificate, &signed.signature);
        by.store
            .write(move |ctx| ctx.record_signed(&record))
            .await
            .expect("write");
        to_server.sync(&by.store).await.expect("sync");
        let deadline = Instant::now() + WAIT;
        while server.status().await.is_err() {
            assert!(Instant::now() < deadline, "never let in");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn projects(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .store
            .read(list_projects)
            .expect("projects")
            .into_iter()
            .map(|p| p.name)
            .collect();
        names.sort();
        names
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn server_process_pairs_syncs_and_updates_only_with_approval() {
    let env = Env::new();
    let original = std::fs::read(&env.exe).expect("read");
    let mut server = env.start();
    // First start with nothing paired: a window opens on its own (D9).
    server.wait_for_line("pairing window open");

    // Pairing from the CLI, then sync through the server process.
    let link = env.pairing_link();
    let a = Peer::new().await;
    a.mesh.pair(&link).await.expect("pair a");
    let to_server = a.client(&link);
    let (version, compat) = to_server.hello("0.0.0").await.expect("hello");
    assert_eq!((version.as_str(), compat), (RUNNING, Compatibility::Same));
    let refused = to_server.status().await;
    assert!(matches!(refused, Err(ProtocolError::NotAccepted)));
    a.take_in(&to_server, &link).await;

    let status = to_server.status().await.expect("status");
    assert_eq!(status.tools.len(), 3);
    for tool in &status.tools {
        assert!(!tool.found, "{tool:?}");
        assert!(tool.install.is_some() || tool.docs.starts_with("https://"));
    }

    a.store
        .write(|ctx| ctx.create_project("Made on A").map(drop))
        .await
        .expect("write");
    to_server.sync(&a.store).await.expect("sync a");

    let b_link = env.pairing_link();
    let b = Peer::new().await;
    b.mesh.pair(&b_link).await.expect("pair b");
    b.store
        .write(|ctx| ctx.create_project("Made on B").map(drop))
        .await
        .expect("write");
    let b_to_server = b.client(&b_link);
    b.ask(&b_to_server, (&a, &to_server)).await;
    b_to_server.sync(&b.store).await.expect("sync b");
    to_server.sync(&a.store).await.expect("sync a again");
    // The server runs the full core, so its built-in General project comes
    // along (the same fixed id on every device).
    let both = vec![
        "General".to_owned(),
        "Made on A".to_owned(),
        "Made on B".to_owned(),
    ];
    assert_eq!(a.projects(), both);
    assert_eq!(b.projects(), both);

    // A pairing window is single use: a second device can't reuse the link.
    let late = Peer::new().await;
    assert!(late.mesh.pair(&b_link).await.is_err());

    // Restart: pins and data survive, no new pairing.
    assert_eq!(server.terminate(), 0);
    drop(server);
    let mut server = env.start();
    let peers: serde_json::Value =
        serde_json::from_slice(&std::fs::read(env.state.join("peers.json")).expect("peers"))
            .expect("json");
    assert_eq!(peers["pinned"].as_array().map(Vec::len), Some(2));
    a.mesh.set_peer_addrs(link.listener, link.addrs.clone());
    let c = Peer::new().await;
    let c_link = env.pairing_link();
    c.mesh.pair(&c_link).await.expect("pair c");
    c.ask(&c.client(&c_link), (&a, &to_server)).await;
    c.client(&c_link).sync(&c.store).await.expect("sync c");
    assert_eq!(
        c.projects(),
        both,
        "the server kept the data across restarts"
    );

    // Attack: a device that was never paired can't even ask.
    let stranger = Peer::new().await;
    stranger.mesh.trust().pin(link.listener);
    stranger
        .mesh
        .set_peer_addrs(link.listener, link.addrs.clone());
    let err = stranger
        .client(&link)
        .start_update()
        .await
        .expect_err("stranger");
    assert!(matches!(err, ProtocolError::Mesh(_)), "{err}");

    // Attack: an unpaired (revoked) device is cut off.
    let b_id = b.mesh.local_id().to_hex();
    // The user at the server can let a device use it (D35), only a paired one.
    let (ok, out) = env.cli(&["allow", &b_id]);
    assert!(ok, "{out}");
    let (ok, out) = env.cli(&["allow", &"ab".repeat(32)]);
    assert!(!ok, "{out}");
    let (ok, out) = env.cli(&["unpair", &b_id]);
    assert!(ok, "{out}");
    let err = b_to_server.start_update().await.expect_err("revoked");
    assert!(matches!(err, ProtocolError::Mesh(_)), "{err}");
    // Its removal is recorded, so every other device hears of it.
    let db = rusqlite::Connection::open_with_flags(
        env.state.join("aitvaras.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("db");
    assert_eq!(
        aitvaras_store::devices::standing(&db, &b_id).expect("standing"),
        aitvaras_store::devices::Standing::Removed
    );

    // Attack: an older signed release (a downgrade or a replayed
    // manifest) is refused after approval; nothing changes.
    env.feed.publish(&env.key, OLDER, good_archive(OLDER));
    let card = to_server.start_update().await.expect("card");
    to_server.decide(card, true).await.expect("approve");
    wait_until(|| {
        env.feed
            .hits()
            .iter()
            .any(|h| h.ends_with(aitvarasd::update::SIGNATURE_NAME))
    });
    to_server.status().await.expect("still running");
    assert_eq!(std::fs::read(&env.exe).expect("read"), original);
    // Replaying the approval runs nothing again.
    let err = to_server.decide(card, true).await.expect_err("replay");
    assert!(err.to_string().contains("already answered"), "{err}");
    assert!(env.feed.hits().iter().all(|h| !h.starts_with("download/")));

    // A good update: nothing happens until the card is approved, then the
    // binary is replaced and the service exits for systemd to restart it.
    env.feed.publish(&env.key, NEWER, good_archive(NEWER));
    let card = to_server.start_update().await.expect("card");
    assert_eq!(
        std::fs::read(&env.exe).expect("read"),
        original,
        "not before approval"
    );
    to_server.decide(card, true).await.expect("approve");
    assert_eq!(
        server.wait_exit(),
        i32::from(aitvarasd::updater::RESTART_EXIT_CODE)
    );
    assert_eq!(std::fs::read(&env.exe).expect("read"), fake_binary(NEWER));
    assert_eq!(
        std::fs::read(env.exe.with_file_name("aitvarasd.previous")).expect("previous"),
        original
    );
    // The logs never carried what was synced.
    let rest: Vec<String> = server.lines.try_iter().collect();
    assert!(rest.iter().all(|l| !l.contains("Made on")), "{rest:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_run_on_the_same_state_refuses_and_leaves_the_service_alone() {
    let env = Env::new();
    let _server = env.start();
    let link = env.pairing_link();
    let a = Peer::new().await;
    a.mesh.pair(&link).await.expect("pair");
    let client = a.client(&link);
    a.take_in(&client, &link).await;
    env.feed.publish(&env.key, OLDER, good_archive(OLDER));
    let card = client.start_update().await.expect("card");

    // Someone types `aitvarasd` (run is the default) while the service runs.
    let out = env.command().output().expect("second run");
    assert!(!out.status.success());
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(log.contains("already running"), "{log}");

    // The live service's card is still pending and can be answered.
    client
        .decide(card, false)
        .await
        .expect("card still pending");
    client.status().await.expect("service still answers");
}

/// What systemd does after either: starts it again on the same state.
#[test]
fn the_service_starts_again_after_a_failed_start_and_after_a_kill() {
    let env = Env::new();
    std::fs::create_dir_all(env.state.join("aitvaras.db")).expect("a folder in the way");
    let out = env.command().arg("run").output().expect("run");
    assert_eq!(out.status.code(), Some(1), "systemd tries again");
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(log.contains("aitvarasd failed"), "{log}");

    std::fs::remove_dir(env.state.join("aitvaras.db")).expect("remove");
    let mut server = env.start();
    server.child.kill().expect("kill");
    server.child.wait().expect("wait");
    let mut again = env.start();
    // The killed one's socket is still there until this one replaces it.
    wait_until(|| env.cli(&["status"]).0);
    assert_eq!(again.terminate(), 0);
}

/// Each try copies the whole database, so it doesn't end for systemd to
/// start it again at once. Stopping it still works.
#[test]
fn a_failed_update_of_the_database_waits_before_the_next_try() {
    // What is in the way of the copy or of putting it back.
    for (in_the_way, said, advice) in [
        (None, "restored from its backup", "to try again now"),
        (Some("backups"), "was not migrated", "to try again now"),
        (
            Some("aitvaras.db.restoring/x"),
            "could not be restored",
            "then restart aitvarasd",
        ),
    ] {
        let env = Env::new();
        std::fs::create_dir_all(&env.state).expect("dir");
        let db = env.state.join("aitvaras.db");
        let mut conn = rusqlite::Connection::open(&db).expect("open");
        aitvaras_store::migrate_to(&mut conn, 1).expect("migrate");
        // The next migration creates this table.
        conn.execute_batch("CREATE TABLE chats (mine TEXT)")
            .expect("table");
        drop(conn);
        if let Some(path) = in_the_way.map(|name| env.state.join(name)) {
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
            std::fs::write(path, "").expect("file");
        }
        let mut server = env.spawn();
        server.wait_for_line(said);
        server.wait_for_line(advice);
        assert_eq!(server.terminate(), 0);
        assert_eq!(user_version(&db), 1);
    }
}

/// At the end of the wait the server ends with the code that keeps systemd
/// from starting it again, and its advice gets the data back, also what was
/// only in the write-ahead log.
#[test]
fn a_database_that_was_not_restored_comes_back_from_its_backup() {
    let env = Env::new();
    std::fs::create_dir_all(env.state.join("aitvaras.db.restoring/x")).expect("in the way");
    let db = env.state.join("aitvaras.db");
    let beside = |suffix: &str| env.state.join(format!("aitvaras.db{suffix}"));
    // As a crash leaves it: the last changes are in the WAL alone.
    let open = env.home.join("open.db");
    let mut conn = rusqlite::Connection::open(&open).expect("open");
    conn.pragma_update(None, "journal_mode", "WAL")
        .expect("wal");
    aitvaras_store::migrate_to(&mut conn, 1).expect("migrate");
    conn.execute_batch(
        "PRAGMA wal_checkpoint(TRUNCATE);
         CREATE TABLE chats (mine TEXT); INSERT INTO chats VALUES ('kept');",
    )
    .expect("table");
    std::fs::copy(&open, &db).expect("copy");
    std::fs::copy(env.home.join("open.db-wal"), beside("-wal")).expect("copy");
    drop(conn);

    let mut server = env.spawn_with(&[("AITVARASD_TEST_MIGRATE_AGAIN_MS", "1")]);
    server.wait_for_line("then restart aitvarasd");
    assert_eq!(server.wait_exit(), 78);

    // A log that is left would be replayed over the backup.
    std::fs::write(beside("-wal"), "what the failed update left").expect("write");
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let _ = std::fs::remove_file(beside(suffix));
    }
    let backups = std::fs::read_dir(env.state.join("backups")).expect("backups");
    let backup = backups
        .map(|entry| entry.expect("entry").path())
        .find(|path| path.extension().is_some_and(|end| end == "bak"))
        .expect("a backup");
    std::fs::copy(backup, &db).expect("copy");
    let conn = rusqlite::Connection::open(&db).expect("open");
    let mine: String = conn
        .query_row("SELECT mine FROM chats", [], |row| row.get(0))
        .expect("row");
    assert_eq!(mine, "kept");
    // What failed is out of the way: the server updates it and runs.
    conn.execute_batch("DROP TABLE chats").expect("drop");
    drop(conn);
    std::fs::remove_dir_all(env.state.join("aitvaras.db.restoring")).expect("remove");
    let mut server = env.start();
    assert_eq!(server.terminate(), 0);
}

#[test]
fn a_database_from_a_newer_build_is_left_alone_and_the_service_stops() {
    let env = Env::new();
    std::fs::create_dir_all(&env.state).expect("dir");
    let db = env.state.join("aitvaras.db");
    // A database from a newer build: refused, untouched.
    let conn = rusqlite_open(&db);
    drop(conn);
    let out = env.command().arg("run").output().expect("run");
    assert!(!out.status.success());
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(log.contains("newer aitvarasd"), "{log}");
    assert_eq!(user_version(&db), 999);
}

#[test]
fn the_cli_explains_when_the_service_is_not_running() {
    let env = Env::new();
    let (ok, out) = env.cli(&["pair"]);
    assert!(!ok);
    // With the folder it looked in: the service may use another one.
    assert!(out.contains("No aitvarasd answers in"), "{out}");
    assert!(out.contains(&*env.state.to_string_lossy()), "{out}");
    assert!(
        out.contains("--state-dir") && !out.contains("restart"),
        "{out}"
    );
    let (ok, out) = env.cli(&["version"]);
    assert!(ok);
    assert_eq!(out.trim(), RUNNING);
    let (ok, out) = env.cli(&["probe"]);
    assert!(!ok, "missing CLIs exit non-zero");
    assert!(out.contains("claude.ai/install.sh"), "{out}");
}

fn rusqlite_open(path: &Path) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(path).expect("open");
    conn.pragma_update(None, "user_version", 999)
        .expect("version");
    conn
}

fn user_version(path: &Path) -> u32 {
    rusqlite::Connection::open(path)
        .expect("open")
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .expect("version")
}

fn wait_until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "condition not reached");
        std::thread::sleep(Duration::from_millis(10));
    }
}

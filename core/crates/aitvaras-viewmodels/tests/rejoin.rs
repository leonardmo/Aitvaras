//! A removed device comes back with a new key (D11), over the in-memory
//! mesh: a Mac and a server rejoining, copies and settings that follow the
//! new key, the key swap breaking off at every step, and the attack the
//! removal is for: a thief who holds the old key.
#![allow(clippy::unwrap_used)]

mod approving;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use aitvaras_agents::InputId;
use aitvaras_agents::transcript::Row;
use aitvaras_mesh::{
    DeviceId, DeviceIdentity, MemoryMesh, MemoryNetwork, MemorySecretStore, Mesh, MeshError,
    PairingError, SecretStore,
};
use aitvaras_model::{ChatId, ProjectId, RunsOn, StorageMode};
use aitvaras_peer::protocol::{Envelope, Request};
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::chats::{self, NewChat};
use aitvaras_store::devices::{self, Standing};
use aitvaras_store::{mirrors, ops};
use aitvaras_testkit::{ManualClock, RecordingNotifier, SequentialIds};
use aitvaras_viewmodels::{
    AgentSource, Core, CoreConfig, MeshSetup, MoveOptions, NewChatsRunOn, ProjectMirrors,
    ProjectStorage,
};

const SECRET: &str = "device-identity";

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

/// A Keychain that can refuse to store.
#[derive(Debug, Default)]
struct Keychain {
    inner: MemorySecretStore,
    /// Fails the store calls from this one on (1 is the next one).
    fail_from: AtomicUsize,
    /// After this many more store calls, another program locks the
    /// database at the path, and lets go once this is dropped.
    lock_after: std::sync::Mutex<Option<(usize, PathBuf)>>,
    locked: std::sync::Mutex<Option<rusqlite::Connection>>,
}

impl Keychain {
    fn fail_from(&self, call: usize) {
        self.fail_from.store(call, Ordering::SeqCst);
    }

    /// A copy of the key, as a thief would take it.
    fn stolen(&self) -> Arc<Keychain> {
        let copy = Keychain::default();
        let key = self.inner.load(SECRET).unwrap().unwrap();
        copy.inner.store(SECRET, &key).unwrap();
        Arc::new(copy)
    }

    fn key(&self) -> DeviceIdentity {
        DeviceIdentity::load_or_create(&self.inner).unwrap()
    }

    fn holds_one_key(&self) -> bool {
        DeviceIdentity::load_or_create(&self.inner).is_ok()
    }
}

impl SecretStore for Keychain {
    fn load(&self, name: &str) -> Result<Option<zeroize::Zeroizing<Vec<u8>>>, MeshError> {
        self.inner.load(name)
    }

    fn store(&self, name: &str, value: &[u8]) -> Result<(), MeshError> {
        assert_eq!(name, SECRET);
        match self.fail_from.load(Ordering::SeqCst) {
            0 => {}
            1 => return Err(MeshError::SecretStore("locked".into())),
            n => self.fail_from.store(n - 1, Ordering::SeqCst),
        }
        self.inner.store(name, value)?;
        let mut lock_after = self.lock_after.lock().unwrap();
        if let Some((left, path)) = lock_after.as_mut() {
            *left -= 1;
            if *left == 0 {
                let other = rusqlite::Connection::open(path).unwrap();
                other.execute_batch("BEGIN IMMEDIATE").unwrap();
                *self.locked.lock().unwrap() = Some(other);
                *lock_after = None;
            }
        }
        Ok(())
    }
}

struct Peer {
    core: Arc<Core>,
    mesh: MemoryMesh,
    keys: Arc<Keychain>,
    dir: Arc<tempfile::TempDir>,
    n: u8,
    name: &'static str,
}

impl Peer {
    fn id(&self) -> String {
        self.mesh.local_id().to_hex()
    }

    fn store(&self) -> &aitvaras_store::Store {
        self.core.store()
    }

    fn peers_file(&self) -> PathBuf {
        self.dir.path().join("peers.json")
    }

    fn link(&self) -> String {
        self.mesh.open_pairing().encode()
    }

    fn standing(&self, id: &str) -> Standing {
        let id = id.to_owned();
        self.store()
            .read(move |conn| devices::standing(conn, &id))
            .unwrap()
    }

    fn mirror(&self, chat: ChatId) -> Option<mirrors::Mirror> {
        self.store().read(|conn| mirrors::get(conn, chat)).unwrap()
    }

    fn text(&self, chat: ChatId) -> String {
        self.store()
            .read(|conn| mirrors::range(conn, chat, 1, 100))
            .unwrap()
            .into_iter()
            .map(|r| r.json)
            .collect()
    }

    fn buried(&self, chat: ChatId) -> bool {
        self.store()
            .read(|conn| mirrors::is_deleted(conn, chat))
            .unwrap()
    }

    fn owns(&self, chat: ChatId) -> bool {
        self.store()
            .read(|conn| chats::get(conn, chat))
            .unwrap()
            .is_some()
    }

    fn settings(&self, project: &str) -> aitvaras_model::ProjectSettings {
        let project: ProjectId = project.parse().unwrap();
        self.store()
            .read(|conn| ops::project_settings(conn, project))
            .unwrap()
    }

    async fn chat_as(&self, chat: ChatId, project: &str, text: &str) {
        let project: ProjectId = project.parse().unwrap();
        let row = user(text);
        self.store()
            .write(move |ctx| {
                chats::create(ctx, &NewChat::by_user(chat, project, "claude", "Trip"))?;
                chats::write_rows(ctx, chat, &[(1, row)])?;
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn chat(&self, project: &str, text: &str) -> ChatId {
        let chat = ChatId::new(self.store().ids().as_ref());
        self.chat_as(chat, project, text).await;
        chat
    }

    async fn say(&self, chat: ChatId, text: &str) {
        let row = user(text);
        self.store()
            .write(move |ctx| {
                let at = chats::get(ctx.conn(), chat)?.unwrap().rows + 1;
                chats::write_rows(ctx, chat, &[(at, row)])?;
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn delete(&self, chat: ChatId) {
        let card = self.core.delete_chat(&chat.to_string()).await.unwrap();
        self.core.approve(&card, false).await.unwrap();
        eventually(async || !self.owns(chat)).await;
    }

    /// Syncs and pulls mirrors now, rather than at the next minute.
    async fn catch_up(&self) {
        for device in self.mesh.trust().pinned() {
            let client = aitvaras_peer::PeerClient::new(
                Arc::new(self.mesh.clone()),
                device,
                Duration::from_secs(2),
            );
            let _ = client.sync(self.store()).await;
        }
        let _ = self.core.pull_mirrors().await;
    }

    async fn caught_up(&self) -> &Self {
        self.catch_up().await;
        self
    }

    async fn has_chat_folder(&self, project: &str) {
        let dir = self.dir.path().join("site");
        std::fs::create_dir_all(&dir).unwrap();
        self.core
            .set_project_folder(project, Some(dir.to_string_lossy().into()))
            .await
            .unwrap();
    }

    /// Quits and starts again, with what it stored.
    async fn restart(self, net: &MemoryNetwork) -> Peer {
        let (keys, dir, n, name) = (self.keys.clone(), self.dir.clone(), self.n, self.name);
        self.core.shutdown().await;
        drop(self);
        start(net, n, name, keys, dir).await
    }
}

fn user(text: &str) -> String {
    serde_json::to_string(&Row::User {
        input: InputId(uuid::Uuid::nil()),
        text: text.into(),
        accepted: true,
        attachments: Vec::new(),
        into_turn: false,
    })
    .unwrap()
}

/// Starts each run with its own op IDs.
static STARTS: AtomicUsize = AtomicUsize::new(0);

async fn start(
    net: &MemoryNetwork,
    n: u8,
    name: &'static str,
    keys: Arc<Keychain>,
    dir: Arc<tempfile::TempDir>,
) -> Peer {
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.frame = Duration::from_millis(1);
    config.clock = Some(ManualClock::new());
    let run = STARTS.fetch_add(1, Ordering::SeqCst) as u64;
    config.ids = Some(SequentialIds::with_prefix(u64::from(n) + 1000 * run));
    config.agents = AgentSource::Disabled;
    config.home = Some(dir.path().join("home"));
    let core = Core::open(config, RecordingNotifier::new()).await.unwrap();
    let peers_file = dir.path().join("peers.json");
    let identity = core
        .device_identity(keys.clone(), &peers_file)
        .await
        .unwrap();
    let (mesh, inbox) = net.join_identity(identity);
    for id in aitvaras_peer::Peers::load(&peers_file).pinned {
        mesh.trust().pin(DeviceId::from_hex(&id).unwrap());
    }
    core.attach_mesh(MeshSetup {
        network: Arc::new(mesh.clone()),
        inbox,
        peers_file,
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
        keys,
        dir,
        n,
        name,
    }
}

async fn peer(net: &MemoryNetwork, n: u8, name: &'static str) -> Peer {
    let dir = Arc::new(tempfile::tempdir().unwrap());
    start(net, n, name, Arc::default(), dir).await
}

#[track_caller]
fn eventually(done: impl AsyncFnMut() -> bool) -> impl Future<Output = ()> {
    eventually_at(std::panic::Location::caller(), done)
}

async fn eventually_at(at: &std::panic::Location<'_>, mut done: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !done().await {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {at}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn knows(peer: &Peer, project: &str) {
    let p: ProjectId = project.parse().unwrap();
    eventually(async || {
        peer.store()
            .read(|conn| ops::get_project(conn, p))
            .unwrap()
            .is_some()
    })
    .await;
}

/// `holder`'s copy of `chat` comes from `owner` and contains `text`.
#[track_caller]
fn copied(holder: &Peer, chat: ChatId, owner: &str, text: &str) -> impl Future<Output = ()> {
    eventually(async move || {
        holder.catch_up().await;
        holder.mirror(chat).is_some_and(|m| m.head.owner == owner)
            && holder.text(chat).contains(text)
    })
}

/// A server, and a Mac and a phone each paired only with it. The Mac made
/// a project all three know.
async fn three() -> (Peer, Peer, Peer, MemoryNetwork, String) {
    let net = MemoryNetwork::new();
    let server = peer(&net, 1, "Server").await;
    let mac = peer(&net, 2, "Mac").await;
    let phone = peer(&net, 3, "Phone").await;
    mac.core.pair(&server.link()).await.unwrap();
    let project = mac.core.create_project("Site").await.unwrap().id;
    knows(&server, &project).await;
    phone.core.pair(&server.link()).await.unwrap();
    approving::let_in(&mac.core, &phone.core).await;
    knows(&phone, &project).await;
    approving::may_use_each_other(&[&server.core, &mac.core, &phone.core]).await;
    (server, mac, phone, net, project)
}

/// The Mac was removed and didn't hear of it: it can't talk to anyone.
/// Pairing again gives it a new key, and everything goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_mac_comes_back_and_its_copies_keep_updating() {
    let (server, mac, phone, net, project) = three().await;
    let (old, author) = (mac.id(), mac.store().device());
    let chat = mac.chat(&project, "Rome").await;
    let gone = mac.chat(&project, "Old trip").await;
    for holder in [&server, &phone] {
        copied(holder, chat, &old, "Rome").await;
        copied(holder, gone, &old, "Old trip").await;
    }

    // Keep it out of both the goodbye and the sync that carries its
    // removal. Once both peers have cut it off, try the old key online.
    let key = mac.mesh.local_id();
    net.set_online(key, false);
    server.core.unpair(&old).await.unwrap();
    eventually(async || {
        phone.caught_up().await.standing(&old) == Standing::Removed
            && phone.mesh.trust().is_removed(&key)
    })
    .await;
    net.bring_back(key);
    assert_ne!(mac.standing(&old), Standing::Removed, "it isn't told");
    // What it does meanwhile reaches nobody.
    mac.say(chat, "Florence").await;
    mac.delete(gone).await;
    server.core.pull_mirrors().await.unwrap();
    assert!(!server.text(chat).contains("Florence"));
    assert!(server.mirror(gone).is_some());

    mac.core.pair(&server.link()).await.unwrap();
    approving::let_in(&phone.core, &mac.core).await;
    let new = mac.id();
    assert_ne!(new, old);
    assert_eq!(mac.store().device(), author, "its changes stay its own");
    assert!(mac.owns(chat), "no chat is lost");
    assert!(mac.keys.holds_one_key(), "the old key is gone");
    eventually(async || server.caught_up().await.standing(&new) == Standing::Paired).await;
    for holder in [&server, &phone] {
        copied(holder, chat, &new, "Florence").await;
        assert_eq!(holder.mirror(chat).unwrap().head.hops, 1);
        eventually(async || {
            holder.catch_up().await;
            holder.buried(gone) && holder.mirror(gone).is_none()
        })
        .await;
        assert_eq!(holder.standing(&old), Standing::Removed);
    }
    mac.say(chat, "Naples").await;
    copied(&phone, chat, &new, "Naples").await;

    // Across a restart, and removed and back once more.
    let mac = mac.restart(&net).await;
    assert_eq!(mac.id(), new);
    server.core.unpair(&new).await.unwrap();
    mac.core.pair(&server.link()).await.unwrap();
    approving::let_in(&phone.core, &mac.core).await;
    assert_ne!(mac.id(), new);
    mac.say(chat, "Palermo").await;
    copied(&phone, chat, &mac.id(), "Palermo").await;
    assert_eq!(phone.mirror(chat).unwrap().head.hops, 2);
}

/// The Mac knows it was removed (its own log says so): it doesn't try the
/// old key.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mac_that_heard_of_its_removal_changes_its_key_before_pairing() {
    let (server, mac, phone, _net, project) = three().await;
    let old = mac.id();
    let chat = mac.chat(&project, "Rome").await;
    copied(&server, chat, &old, "Rome").await;
    let id = old.clone();
    mac.store()
        .write(move |ctx| ctx.record_removed(&id))
        .await
        .unwrap();
    mac.core.pair(&server.link()).await.unwrap();
    approving::let_in(&phone.core, &mac.core).await;
    assert_ne!(mac.id(), old);
    copied(&server, chat, &mac.id(), "Rome").await;
    // The server hears of the old key's end through the Mac.
    eventually(async || server.caught_up().await.standing(&old) == Standing::Removed).await;
    assert!(
        !server
            .mesh
            .trust()
            .pinned()
            .iter()
            .any(|d| d.to_hex() == old)
    );
}

/// A device that can't be told apart from a removed one by anything but
/// its key pairs as ever: pairing again doesn't change a key in use.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pairing_again_without_a_removal_keeps_the_key() {
    let (server, mac, _phone, _net, _project) = three().await;
    let id = mac.id();
    mac.core.pair(&server.link()).await.unwrap();
    assert_eq!(mac.id(), id);
    assert!(!server.core.prepare_pairing(false).await.unwrap());
}

/// The Mac removed the server, which didn't hear of it. Its old link is
/// refused with what to do, and `pair --new-key` brings it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_server_comes_back() {
    let (server, mac, phone, _net, project) = three().await;
    let (old, author) = (server.id(), server.store().device());
    let chat = server.chat(&project, "Backups").await;
    copied(&mac, chat, &old, "Backups").await;
    copied(&phone, chat, &old, "Backups").await;
    mac.core.unpair(&old).await.unwrap();

    let refused = mac.core.pair(&server.link()).await.unwrap_err().to_string();
    assert!(refused.contains("pair --new-key"), "{refused}");
    assert_eq!(server.id(), old);

    assert!(server.core.prepare_pairing(true).await.unwrap());
    let new = server.id();
    assert_ne!(new, old);
    assert_eq!(server.store().device(), author);
    assert!(server.keys.holds_one_key());
    // Every device was paired with the old key.
    assert!(server.mesh.trust().pinned().is_empty());
    assert!(
        aitvaras_peer::Peers::load(&server.peers_file())
            .pinned
            .is_empty()
    );

    mac.core.pair(&server.link()).await.unwrap();
    approving::let_in(&phone.core, &server.core).await;
    server.say(chat, "Nightly").await;
    copied(&mac, chat, &new, "Nightly").await;
    // The phone pairs again, and gets the Mac's and the server's chats.
    phone.core.pair(&server.link()).await.unwrap();
    copied(&phone, chat, &new, "Nightly").await;
    let macs = mac.chat(&project, "Rome").await;
    copied(&phone, macs, &mac.id(), "Rome").await;
    eventually(async || phone.caught_up().await.standing(&old) == Standing::Removed).await;
    eventually(async || phone.caught_up().await.standing(&new) == Standing::Paired).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_heard_of_its_removal_changes_its_key_by_itself() {
    let (server, mac, _phone, _net, _project) = three().await;
    let old = server.id();
    let id = old.clone();
    server
        .store()
        .write(move |ctx| ctx.record_removed(&id))
        .await
        .unwrap();
    assert!(server.core.prepare_pairing(false).await.unwrap());
    assert!(!server.core.prepare_pairing(false).await.unwrap(), "once");
    mac.core.pair(&server.link()).await.unwrap();
    assert_ne!(server.id(), old);
}

/// Settings that name the old key mean the new one, everywhere, and can
/// be changed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn settings_follow_the_new_key() {
    let (server, mac, phone, _net, project) = three().await;
    let old = mac.id();
    let core = &mac.core;
    core.set_project_mirrors(
        &project,
        ProjectMirrors::Selected {
            devices: vec![server.id(), old.clone()],
        },
    )
    .await
    .unwrap();
    core.set_project_storage(
        &project,
        ProjectStorage::OneDevice {
            device: old.clone(),
        },
    )
    .await
    .unwrap();
    core.set_project_runs_on(
        &project,
        NewChatsRunOn::Device {
            device: old.clone(),
        },
    )
    .await
    .unwrap();
    let (id, device): (ProjectId, _) = (project.parse().unwrap(), old.clone());
    mac.store()
        .write(move |ctx| ctx.set_project_created_on(id, &device))
        .await
        .unwrap();
    let says = |peer: &Peer, id: &str| {
        let s = peer.settings(&project);
        s.storage == StorageMode::OneDevice { device: id.into() }
            && s.created_on.as_deref() == Some(id)
            && s.runs_on == RunsOn::Device { device: id.into() }
            && s.mirrors
                == aitvaras_model::MirrorSetting::Selected {
                    devices: vec![server.id(), id.into()],
                }
    };
    eventually(async || says(phone.caught_up().await, &old)).await;

    server.core.unpair(&old).await.unwrap();
    mac.core.pair(&server.link()).await.unwrap();
    approving::let_in(&phone.core, &mac.core).await;
    let new = mac.id();
    for peer in [&mac, &server, &phone] {
        eventually(async || says(peer.caught_up().await, &new)).await;
    }
    // A chat still starts there, and the settings change as ever.
    mac.core
        .set_project_storage(&project, ProjectStorage::LinkedFolder)
        .await
        .unwrap();
    mac.core
        .set_project_mirrors(
            &project,
            ProjectMirrors::Selected {
                devices: vec![server.id(), new.clone()],
            },
        )
        .await
        .unwrap();
    eventually(async || {
        phone.caught_up().await.settings(&project).storage == StorageMode::LinkedFolder
    })
    .await;
}

/// The swap can break off at every step; the next pairing, or the next
/// start, ends it, with one key, every chat, and working copies.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_swap_that_breaks_off_is_finished_later() {
    // The Keychain refuses the two keys (1), or, after the database
    // committed, the new key alone (2).
    for fails in [1, 2] {
        for restarts in [false, true] {
            let (server, mac, phone, net, project) = three().await;
            let old = mac.id();
            let chat = mac.chat(&project, "Rome").await;
            copied(&server, chat, &old, "Rome").await;
            server.core.unpair(&old).await.unwrap();
            let pinned_before = std::fs::read(mac.peers_file()).unwrap();

            mac.keys.fail_from(fails);
            mac.core.pair(&server.link()).await.unwrap_err();
            let committed = mac.store().read(devices::key_in_use).unwrap();
            assert_eq!(committed.is_some(), fails == 2);
            assert_eq!(mac.keys.holds_one_key(), fails == 1, "the old key stays");
            assert_eq!(mac.id(), old, "the mesh only takes a settled key");
            // The Keychain still refuses: nothing gets lost.
            mac.core.pair(&server.link()).await.unwrap_err();
            mac.keys.fail_from(0);

            let mac = if restarts {
                // Broken off before the saved pairings went.
                std::fs::write(mac.peers_file(), pinned_before).unwrap();
                let mac = mac.restart(&net).await;
                assert!(mac.keys.holds_one_key());
                assert_eq!(mac.id() != old, fails == 2);
                if fails == 2 {
                    assert_eq!(Some(mac.id()), committed);
                    // A new key starts over: it trusts none of the old pins,
                    // and none of the user's devices trusts it before it
                    // pairs.
                    assert!(mac.mesh.trust().pinned().is_empty());
                    let new = DeviceId::from_hex(&mac.id()).unwrap();
                    assert!(!server.mesh.trust().is_pinned(&new));
                }
                mac
            } else {
                mac
            };
            mac.core.pair(&server.link()).await.unwrap();
            approving::let_in(&phone.core, &mac.core).await;
            assert_ne!(mac.id(), old);
            if let Some(committed) = committed {
                assert_eq!(mac.id(), committed, "no second key");
            }
            assert!(mac.keys.holds_one_key());
            mac.say(chat, "Florence").await;
            copied(&server, chat, &mac.id(), "Florence").await;
        }
    }
}

/// Broken off after the database took the new key, while the mesh still
/// runs the old one (#333): the old pairings are gone from memory, so
/// nothing can write them back to the file. This device's own new key is no
/// other device either: it isn't trusted, listed or announced.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_change_that_breaks_off_keeps_no_old_pairing() {
    let (server, mac, _phone, _net, _project) = three().await;
    let (old, link) = (mac.id(), server.link());
    assert!(!mac.mesh.trust().pinned().is_empty());
    mac.keys.fail_from(2);
    mac.core.prepare_pairing(true).await.unwrap_err();
    let new = mac.store().read(devices::key_in_use).unwrap().unwrap();
    assert_eq!(mac.id(), old, "the mesh has the old key");
    let none_left = || {
        assert_eq!(mac.mesh.trust().pinned(), []);
        assert_eq!(mac.mesh.trust().waiting(), []);
        let saved = aitvaras_peer::Peers::load(&mac.peers_file());
        assert_eq!(saved, aitvaras_peer::Peers::default());
        let told = mac.store().read(aitvaras_store::accepted::announced);
        assert!(
            !told.unwrap().unwrap().contains(&new),
            "its own key is news"
        );
    };
    none_left();
    // The change of the devices brings the mesh in line right after. Too
    // little time can only miss a mistake.
    tokio::time::sleep(Duration::from_millis(300)).await;
    none_left();

    // The next pairing goes on with that key.
    mac.keys.fail_from(0);
    mac.core.pair(&link).await.unwrap();
    assert_eq!(mac.id(), new);
}

/// The same when the database is what fails, after the new key is settled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_locked_database_during_a_key_change_keeps_no_old_pairing() {
    let (_server, mac, _phone, _net, _project) = three().await;
    let old = mac.id();
    assert!(!mac.mesh.trust().pinned().is_empty());
    let database = mac.dir.path().join("core.sqlite");
    // Both keys, then the new one alone.
    *mac.keys.lock_after.lock().unwrap() = Some((2, database));
    mac.core.prepare_pairing(true).await.unwrap_err();
    assert!(mac.keys.holds_one_key(), "the new key is settled");
    assert_eq!(mac.id(), old);
    assert_eq!(mac.mesh.trust().pinned(), []);
    let saved = aitvaras_peer::Peers::load(&mac.peers_file());
    assert_eq!(saved, aitvaras_peer::Peers::default());
    mac.keys.locked.lock().unwrap().take();
    assert!(mac.core.prepare_pairing(false).await.unwrap());
    assert_ne!(mac.id(), old);
}

/// The new key counts, and the start that should finish the change can't:
/// something else reads the database, so it stops before the saved pairings
/// go. They are the old key's, and the new one trusts none of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_start_that_cant_finish_the_change_trusts_no_old_pairing() {
    let (_server, mac, _phone, net, _project) = three().await;
    let old = mac.id();
    let pinned_before = std::fs::read(mac.peers_file()).unwrap();
    mac.keys.fail_from(2);
    mac.core.prepare_pairing(true).await.unwrap_err();
    mac.keys.fail_from(0);
    let reader = rusqlite::Connection::open(mac.dir.path().join("core.sqlite")).unwrap();
    reader
        .execute_batch("BEGIN; SELECT count(*) FROM meta;")
        .unwrap();
    // Newer than what the reader sees, so the reader is in the way.
    mac.core.create_project("Later").await.unwrap();
    std::fs::write(mac.peers_file(), pinned_before).unwrap();
    let mac = mac.restart(&net).await;
    assert!(!mac.keys.holds_one_key(), "the start finished the change");
    assert_ne!(mac.id(), old);
    assert_eq!(mac.mesh.trust().pinned(), []);
    let saved = aitvaras_peer::Peers::load(&mac.peers_file());
    assert_eq!(saved, aitvaras_peer::Peers::default());
}

/// Broken off between the Keychain and the database: the new key was
/// never used, so the old one counts and the new one goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_staged_key_the_database_never_recorded_is_dropped() {
    let (server, mac, _phone, net, _project) = three().await;
    let old = mac.id();
    let staged = mac.keys.key().stage_next(mac.keys.as_ref()).unwrap();
    let mac = mac.restart(&net).await;
    assert_eq!(mac.id(), old);
    assert!(mac.keys.holds_one_key());
    server.core.unpair(&old).await.unwrap();
    mac.core.pair(&server.link()).await.unwrap();
    assert_ne!(mac.id(), old);
    assert_ne!(mac.id(), staged.id().to_hex());
}

/// Two pairings at once give one new key.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_pairings_at_once_make_one_key() {
    let (server, mac, _phone, _net, _project) = three().await;
    let old = mac.id();
    server.core.unpair(&old).await.unwrap();
    let link = server.link();
    let (a, b) = tokio::join!(mac.core.pair(&link), mac.core.pair(&link));
    assert!(a.is_ok() || b.is_ok(), "{a:?} {b:?}");
    let replaced = mac.store().read(|c| devices::successor(c, &old)).unwrap();
    assert_eq!(replaced, mac.id());
}

/// Attack: a thief holds the Mac's old key and a paired device that
/// relays whatever the thief says. The old key pairs with nobody, gives
/// nothing and takes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_thief_with_the_old_key_gets_nothing() {
    let (server, mac, phone, net, project) = three().await;
    let old = mac.id();
    let old_mesh = mac.mesh.local_id();
    let chat = mac.chat(&project, "Rome").await;
    let kept = mac.chat(&project, "Paris").await;
    copied(&server, chat, &old, "Rome").await;
    copied(&phone, kept, &old, "Paris").await;
    let stolen = mac.keys.stolen();
    let known = mac.store().read(ops::all_ops).unwrap();
    server.core.unpair(&old).await.unwrap();

    // The thief is first to answer a link the user shows. The key doesn't
    // pair, and the link still works for its owner.
    let dark = MemoryNetwork::new();
    let copy = {
        let dir = Arc::new(tempfile::tempdir().unwrap());
        start(&dark, 7, "Mac", stolen.clone(), dir).await
    };
    assert_eq!(copy.id(), old);
    let link = server.mesh.open_pairing();
    mac.core.pair(&link.encode()).await.unwrap();
    approving::let_in(&phone.core, &mac.core).await;
    let new = mac.id();
    let (thief, _inbox) = net.join_identity(stolen.key());
    let link = server.mesh.open_pairing();
    assert_eq!(
        thief.pair(&link).await,
        Err(MeshError::Pairing(PairingError::Removed))
    );
    // Without the link's secret, it isn't even told.
    let guessed = thief.pair(&link.with_random_secret()).await;
    assert!(
        matches!(guessed, Err(MeshError::Pairing(PairingError::WrongSecret))),
        "{guessed:?}"
    );
    // Every device learned the Mac's key from the list (#159), so the phone
    // answers it until it hears of the removal from the server.
    let gone = DeviceId::from_hex(&old).unwrap();
    eventually(async || {
        phone.catch_up().await;
        phone.standing(&old) == Standing::Removed && !phone.mesh.trust().is_pinned(&gone)
    })
    .await;
    // Nor can it talk: the trust it claims itself counts for nothing.
    for victim in [&server, &mac, &phone] {
        thief.trust().pin(victim.mesh.local_id());
        let body = Envelope::new(Request::App {
            body: serde_json::json!({"type": "mirrorHeads"}),
        });
        let answer = thief
            .request(
                victim.mesh.local_id(),
                body.encode(),
                Duration::from_secs(2),
            )
            .await;
        assert!(matches!(answer, Err(MeshError::NotPaired(_))), "{answer:?}");
        assert!(!victim.mesh.trust().is_pinned(&old_mesh));
    }
    copied(&server, chat, &new, "Rome").await;
    copied(&phone, kept, &new, "Paris").await;

    // The thief runs a copy of the Mac with the old key on a network of
    // its own, with a second device there. It writes into the chat, and
    // hands it on to that device and back, all properly signed.
    copy.store()
        .write(move |ctx| ctx.merge_remote(&known))
        .await
        .unwrap();
    let other = peer(&dark, 8, "Other").await;
    copy.core.pair(&other.link()).await.unwrap();
    // The thief can make its own copy accept anything.
    approving::accept(&copy.core, copy.mesh.trust(), other.mesh.local_id()).await;
    approving::joined(&other.core).await;
    approving::may_use_each_other(&[&copy.core, &other.core]).await;
    knows(&other, &project).await;
    for p in [&copy, &other] {
        p.has_chat_folder(&project).await;
    }
    copy.chat_as(chat, &project, "FORGED").await;
    let lure = Relay::new(&net, &dark, [&copy, &other], [&server, &phone], chat).await;
    let tries = async || {
        let before = lure.offered.load(Ordering::SeqCst);
        // A pull already under way counts for neither.
        eventually(async || {
            server.catch_up().await;
            phone.catch_up().await;
            lure.offered.load(Ordering::SeqCst) >= before + 4
        })
        .await;
        for holder in [&server, &phone] {
            copied(holder, chat, &new, "Rome").await;
            assert!(!holder.text(chat).contains("FORGED"));
            assert!(!holder.buried(chat));
        }
    };
    // The old key as the owner, as before the removal.
    lure.serve(&copy);
    tries().await;
    // Handed on by the old key, as the real one was: the same hops as the
    // real chat, then more.
    let (mut from, mut to) = (&copy, &other);
    for _ in 0..3 {
        from.core
            .move_chat(&chat.to_string(), &to.id(), MoveOptions::default())
            .await
            .unwrap();
        eventually(async || to.owns(chat)).await;
        eventually(async || !from.owns(chat)).await;
        lure.serve(to);
        tries().await;
        (from, to) = (to, from);
    }
    // And deleted, by whoever holds it there.
    from.delete(chat).await;
    lure.serve(from);
    tries().await;
    copy.chat_as(kept, &project, "FORGED").await;
    copy.delete(kept).await;
    lure.serve(&copy);
    tries().await;
    for holder in [&server, &phone] {
        assert!(!holder.buried(kept) && holder.mirror(kept).is_some());
    }
    // The owner goes on.
    mac.say(chat, "Florence").await;
    copied(&phone, chat, &new, "Florence").await;
}

/// A paired device the thief controls: it answers for whichever of the
/// thief's devices it's told to.
struct Relay {
    target: Arc<std::sync::Mutex<DeviceId>>,
    /// How many answers spoke of the chat.
    offered: Arc<AtomicUsize>,
}

impl Relay {
    async fn new(
        net: &MemoryNetwork,
        dark: &MemoryNetwork,
        thief: [&Peer; 2],
        victims: [&Peer; 2],
        chat: ChatId,
    ) -> Relay {
        let (out, _) = dark.join_identity(DeviceIdentity::generate().unwrap());
        for device in thief {
            device.mesh.pair(&out.open_pairing()).await.unwrap();
            approving::accept(&device.core, device.mesh.trust(), out.local_id()).await;
        }
        let (relay, mut inbox) = net.join_identity(DeviceIdentity::generate().unwrap());
        let target = Arc::new(std::sync::Mutex::new(thief[0].mesh.local_id()));
        let offered = Arc::new(AtomicUsize::new(0));
        let (to, count) = (target.clone(), offered.clone());
        tokio::spawn(async move {
            while let Some(incoming) = inbox.recv().await {
                let body = incoming.body.clone();
                if let Some(hello) = approving::hello(&body) {
                    incoming.reply(hello);
                    continue;
                }
                if !String::from_utf8_lossy(&body).contains("mirror") {
                    continue;
                }
                let to = *to.lock().unwrap();
                let answer = out.request(to, body, Duration::from_secs(2)).await;
                if let Ok(answer) = answer {
                    if String::from_utf8_lossy(&answer).contains(&chat.to_string()) {
                        count.fetch_add(1, Ordering::SeqCst);
                    }
                    incoming.reply(answer);
                }
            }
        });
        for victim in victims {
            victim.mesh.pair(&relay.open_pairing()).await.unwrap();
            approving::accept(&victim.core, victim.mesh.trust(), relay.local_id()).await;
        }
        Relay { target, offered }
    }

    fn serve(&self, device: &Peer) {
        *self.target.lock().unwrap() = device.mesh.local_id();
    }
}

/// Copies a device keeps under "Only on" survive its key changing, also
/// while the change is broken off, and while it's removed once more:
/// copies of a device that's gone come from nowhere else.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn copies_kept_by_name_survive_the_new_key() {
    let (server, mac, phone, _net, project) = three().await;
    let chat = phone.chat(&project, "Lisbon").await;
    copied(&mac, chat, &phone.id(), "Lisbon").await;
    mac.core
        .set_project_mirrors(
            &project,
            ProjectMirrors::Selected {
                devices: vec![server.id(), mac.id()],
            },
        )
        .await
        .unwrap();
    server.core.unpair(&mac.id()).await.unwrap();
    server.core.unpair(&phone.id()).await.unwrap();

    mac.keys.fail_from(2);
    mac.core.pair(&server.link()).await.unwrap_err();
    mac.core.pull_mirrors().await.unwrap();
    assert!(mac.mirror(chat).is_some(), "while the swap is broken off");
    mac.keys.fail_from(0);
    mac.core.pair(&server.link()).await.unwrap();
    mac.core.pull_mirrors().await.unwrap();
    assert!(mac.mirror(chat).is_some(), "with the new key");
    let id = mac.id();
    mac.store()
        .write(move |ctx| ctx.record_removed(&id))
        .await
        .unwrap();
    mac.core.pull_mirrors().await.unwrap();
    assert!(mac.mirror(chat).is_some(), "removed once more");
}

/// A listener for a remote sign-in ends when this device gets a new key:
/// it pairs anew, so nothing asked for with the old one goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_key_ends_the_listeners_for_sign_ins() {
    let (server, mac, _phone, _net, _project) = three().await;
    let free = || std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = free().local_addr().unwrap().port();
    let remote = mac.core.on(&server.id()).unwrap();
    remote.relay_login("one", port).await.unwrap();
    let bindable = || std::net::TcpListener::bind(("127.0.0.1", port)).is_ok();
    assert!(!bindable());
    assert!(mac.core.prepare_pairing(true).await.unwrap());
    eventually(async || bindable()).await;
}

/// Attack: a removed device reaches one that hasn't heard of the removal
/// and plants records there to undo it: paired again, with an address, and
/// a newer name on its own record that hides which key was removed. Once
/// the two meet, every device refuses it anyway, also after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_device_cant_undo_it_through_one_that_hasnt_heard() {
    let (server, mac, phone, net, _project) = three().await;
    let (old, old_mesh) = (mac.id(), mac.mesh.local_id());
    // The two learn of each other from the list, through the server.
    eventually(async || {
        mac.catch_up().await;
        phone.catch_up().await;
        phone.mesh.trust().is_pinned(&old_mesh)
            && mac.mesh.trust().is_pinned(&phone.mesh.local_id())
    })
    .await;

    // The phone can't hear of it yet.
    net.set_online(server.mesh.local_id(), false);
    server.core.unpair(&old).await.unwrap();
    // Pushed as the attacker would: its own core wouldn't write this.
    let id = old.clone();
    mac.store()
        .write(move |ctx| ctx.record_addrs(&id, &["192.0.2.66:4000".parse().unwrap()]))
        .await
        .unwrap();
    let ops = mac.store().read(ops::all_ops).unwrap();
    // From here on only the key acts, without the core that would call in.
    let key = mac.keys.key();
    mac.core.shutdown().await;
    drop(mac);
    let (attacker, inbox) = net.join_identity(key);
    drop(inbox);
    attacker.trust().pin(phone.mesh.local_id());
    attacker.trust().pin(server.mesh.local_id());
    let about = ops
        .iter()
        .find(|op| op.field == "meshId" && op.value == old.as_str())
        .unwrap();
    // Paired the way versions before approvals recorded it.
    let find = |field: &str| {
        let mut op = about.clone();
        op.id = uuid::Uuid::new_v4();
        op.ts.wall_ms += 30_000;
        if field != op.field {
            op.field = field.into();
            op.value = 1.into();
        }
        op
    };
    let (again, mut addrs, mut name) = (find("pairedMs"), find("pairedMs"), find("meshId"));
    addrs.field = "addrs".into();
    addrs.value = serde_json::json!(["192.0.2.66:4000"]);
    addrs.ts.counter += 1;
    name.value = "nobody".into();
    name.ts.counter += 2;
    let planted = Envelope::new(Request::SyncPush {
        ops: [again, addrs, name].iter().map(Into::into).collect(),
    });
    attacker
        .request(
            phone.mesh.local_id(),
            planted.encode(),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert_eq!(phone.standing(&old), Standing::Paired, "not heard yet");
    let hidden = |peer: &Peer| {
        peer.store()
            .read(ops::all_ops)
            .unwrap()
            .iter()
            .any(|op| op.field == "meshId" && op.value == "nobody")
    };
    assert!(hidden(&phone), "the planted name arrived");

    net.bring_back(server.mesh.local_id());
    // The removed device stays silent: calling would get it cut off, but the
    // phone must stop syncing to it by itself.
    for victim in [&phone, &server] {
        eventually(async || {
            phone.catch_up().await;
            victim.standing(&old) == Standing::Removed && hidden(victim)
        })
        .await;
        eventually(async || !victim.mesh.trust().is_pinned(&old_mesh)).await;
    }
    for victim in [&phone, &server] {
        let refused = attacker
            .request(
                victim.mesh.local_id(),
                planted.encode(),
                Duration::from_secs(2),
            )
            .await;
        assert!(
            matches!(refused, Err(MeshError::NotPaired(_))),
            "{refused:?}"
        );
    }
    // Broken off before the saved pairing went, it isn't trusted at the
    // next start either.
    let mut saved = aitvaras_peer::Peers::load(&phone.peers_file());
    assert!(!saved.pinned.contains(&old));
    saved.pinned.push(old.clone());
    saved.save(&phone.peers_file()).unwrap();
    let phone = phone.restart(&net).await;
    assert!(!phone.mesh.trust().is_pinned(&old_mesh));
}

#[path = "common/conversation.rs"]
mod conversation;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn conversation_after_repair_and_move() {
    check_later_owner(Change::ReplaceBeforeMove).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn conversation_archived_on_later_owner() {
    check_later_owner(Change::Archive).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn conversation_after_move_and_repair() {
    check_later_owner(Change::ReplaceAfterMove).await;
}

enum Change {
    Archive,
    ReplaceBeforeMove,
    ReplaceAfterMove,
}

async fn check_later_owner(change: Change) {
    let archive = matches!(change, Change::Archive);
    use aitvaras_store::conversation as mail;
    let (server, mac, phone, net, project) = three().await;
    let p = project.parse().unwrap();
    server
        .core
        .set_project_mirrors(&project, ProjectMirrors::Off)
        .await
        .unwrap();
    for device in [&server, &mac, &phone] {
        device.has_chat_folder(&project).await;
        eventually(async || {
            device.caught_up().await.settings(&project).mirrors
                == aitvaras_model::MirrorSetting::Off
        })
        .await;
    }
    let a = server.chat(&project, "Source").await;
    let b = server.chat(&project, "Target").await;
    let first = conversation::conversation_send(server.store(), a, b, p).await;
    eventually(async || {
        server
            .store()
            .read(|c| mail::find(c, b, first.id))
            .unwrap()
            .is_some()
    })
    .await;
    let old = mac.id();
    server
        .core
        .move_chat(&b.to_string(), &old, MoveOptions::default())
        .await
        .unwrap();
    eventually(async || mac.owns(b)).await;
    let replace = async || {
        server.core.unpair(&old).await.unwrap();
        eventually(async || phone.caught_up().await.standing(&old) == Standing::Removed).await;
        mac.core.pair(&server.link()).await.unwrap();
        approving::let_in(&phone.core, &mac.core).await;
        assert_ne!(mac.id(), old);
        eventually(async || {
            server
                .caught_up()
                .await
                .store()
                .read(|c| devices::successor(c, &old))
                .unwrap()
                == mac.id()
        })
        .await;
    };
    if matches!(change, Change::ReplaceBeforeMove) {
        replace().await;
    }
    mac.core.pair(&phone.link()).await.unwrap();
    // A device that came back with a new key has to be allowed again.
    approving::may_use_each_other(&[&server.core, &mac.core, &phone.core]).await;
    mac.core
        .move_chat(&b.to_string(), &phone.id(), MoveOptions::default())
        .await
        .unwrap();
    eventually(async || phone.owns(b)).await;
    if matches!(change, Change::ReplaceAfterMove) {
        replace().await;
    }
    assert!(server.mirror(b).is_none());
    net.set_online(mac.mesh.local_id(), false);
    net.set_online(phone.mesh.local_id(), false);
    let next = conversation::conversation_send(server.store(), a, b, p).await;
    if archive {
        phone
            .core
            .set_chat_archived(&b.to_string(), true)
            .await
            .unwrap();
    }
    net.set_online(phone.mesh.local_id(), true);
    phone.catch_up().await;
    let received = || {
        phone
            .store()
            .read(|c| mail::find(c, b, next.id))
            .unwrap()
            .is_some()
    };
    if archive {
        eventually(async || {
            server
                .store()
                .read(|c| mail::find(c, a, next.id))
                .unwrap()
                .unwrap()
                .1
                .status
                == aitvaras_model::conversation::Status::Failed
        })
        .await;
        phone
            .core
            .set_chat_archived(&b.to_string(), false)
            .await
            .unwrap();
        assert!(!received());
    } else {
        eventually(async || received()).await;
    }
}

/// A server that heard of its removal takes a new key for its next link by
/// itself (plain `aitvarasd pair`); one that didn't keeps its key until
/// it's asked for a new one (`pair --new-key`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_server_takes_a_new_key_only_once_it_heard() {
    for heard in [true, false] {
        let (server, mac, _phone, net, _project) = three().await;
        let old = server.id();
        net.set_online(server.mesh.local_id(), heard);
        mac.core.unpair(&old).await.unwrap();
        if heard {
            eventually(async || {
                server
                    .store()
                    .read(aitvaras_store::accepted::removed_by)
                    .unwrap()
                    .is_some()
            })
            .await;
        }
        assert_eq!(
            server.core.prepare_pairing(false).await.unwrap(),
            heard,
            "heard: {heard}"
        );
        assert_eq!(server.id() != old, heard, "heard: {heard}");
        if !heard {
            // Only now: back online, it hears of the removal at any moment.
            net.set_online(server.mesh.local_id(), true);
            assert!(server.core.prepare_pairing(true).await.unwrap());
            assert_ne!(server.id(), old);
        }
    }
}

//! Letting a new device in (D9), with real keys over the in-memory mesh:
//! who has to say yes, what a waiting device gets, what it shows, and the
//! attacks: forged, replayed and cut-and-pasted approvals, a server or the
//! introducer approving, and keys planted in the replicated list.
#![allow(clippy::unwrap_used)]

mod approving;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use aitvaras_mesh::{DeviceId, DeviceIdentity, MemoryMesh, MemoryNetwork, MemorySecretStore, Mesh};
use aitvaras_peer::{PeerClient, PeerHost, Peers, ProtocolError, StatusReport};
use aitvaras_store::accepted::{self, RecordKind, Signed};
use aitvaras_store::devices::{self, Standing};
use aitvaras_store::ops::{self, EntityKind};
use aitvaras_testkit::{ManualClock, RecordingNotifier, SequentialIds};
use aitvaras_viewmodels::{
    AccessAsk, AgentSource, Core, CoreConfig, DeviceLink, DeviceRole, DeviceRow, DevicesListener,
    DevicesPatch, GroupListener, GroupPatch, GroupState, GroupView, MeshSetup, Network,
    WaitingDevice,
};
use approving::{joined, let_in, let_in_by_any, shown};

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
    keys: Arc<MemorySecretStore>,
    dir: Arc<tempfile::TempDir>,
    name: &'static str,
    notes: Arc<RecordingNotifier>,
    clock: Arc<ManualClock>,
}

static STARTS: AtomicU64 = AtomicU64::new(1);

async fn start(
    net: &MemoryNetwork,
    name: &'static str,
    keys: Arc<MemorySecretStore>,
    dir: Arc<tempfile::TempDir>,
) -> Peer {
    start_with(net, name, keys, dir, None).await
}

/// [`start`], with `gate` between the core and its mesh.
async fn start_with(
    net: &MemoryNetwork,
    name: &'static str,
    keys: Arc<MemorySecretStore>,
    dir: Arc<tempfile::TempDir>,
    gate: Option<Arc<PinGate>>,
) -> Peer {
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.frame = Duration::from_millis(1);
    let clock = ManualClock::new();
    config.clock = Some(clock.clone());
    let run = STARTS.fetch_add(1, Ordering::SeqCst);
    config.ids = Some(SequentialIds::with_prefix(run));
    config.agents = AgentSource::Disabled;
    config.home = Some(dir.path().join("home"));
    let notes = RecordingNotifier::new();
    let core = Core::open(config, notes.clone()).await.unwrap();
    let peers_file = dir.path().join("peers.json");
    let identity = core
        .device_identity(keys.clone(), &peers_file)
        .await
        .unwrap();
    let (mesh, inbox) = net.join_offline(identity);
    for id in Peers::load(&peers_file).pinned {
        mesh.trust().pin(DeviceId::from_hex(&id).unwrap());
    }
    let server = name.starts_with("Server");
    let network: Arc<dyn Network> = match gate {
        Some(gate) => Arc::new(Gated {
            inner: mesh.clone(),
            gate,
        }),
        None => Arc::new(mesh.clone()),
    };
    core.attach_mesh(MeshSetup {
        network,
        inbox,
        peers_file,
        info: Arc::new(Info(name)),
        role: if server {
            DeviceRole::Server
        } else {
            DeviceRole::Screen
        },
        serve_screens: true,
    })
    .unwrap();
    net.bring_back(mesh.local_id());
    Peer {
        core,
        mesh,
        keys,
        dir,
        name,
        notes,
        clock,
    }
}

async fn peer(net: &MemoryNetwork, name: &'static str) -> Peer {
    let dir = Arc::new(tempfile::tempdir().unwrap());
    start(net, name, Arc::default(), dir).await
}

impl Peer {
    fn id(&self) -> String {
        self.mesh.local_id().to_hex()
    }

    fn link(&self) -> String {
        self.mesh.open_pairing().encode()
    }

    fn standing(&self, of: &Peer) -> Standing {
        let id = of.id();
        self.core
            .store()
            .read(move |conn| devices::standing(conn, &id))
            .unwrap()
    }

    fn standing_of(&self, id: &str) -> Standing {
        let id = id.to_owned();
        self.core
            .store()
            .read(move |conn| devices::standing(conn, &id))
            .unwrap()
    }

    fn accepts(&self, of: &Peer) -> bool {
        self.standing(of) == Standing::Paired
    }

    async fn state(&self) -> GroupState {
        self.core.group_state().await.unwrap()
    }

    async fn waiting(&self) -> Vec<WaitingDevice> {
        self.core.waiting_devices().await.unwrap()
    }

    fn client(&self, to: &Peer) -> PeerClient {
        PeerClient::new(
            Arc::new(self.mesh.clone()),
            to.mesh.local_id(),
            Duration::from_secs(2),
        )
    }

    /// The titles of the notifications it posted.
    fn said(&self) -> Vec<String> {
        self.notes.posted().into_iter().map(|n| n.title).collect()
    }

    async fn says(&self, title: &str) {
        eventually(async || {
            self.catch_up().await;
            self.said().iter().any(|t| t == title)
        })
        .await;
    }

    /// Syncs with every device it trusts now.
    async fn catch_up(&self) {
        for device in self.mesh.trust().pinned() {
            let client =
                PeerClient::new(Arc::new(self.mesh.clone()), device, Duration::from_secs(2));
            let _ = client.sync(self.core.store()).await;
        }
    }

    fn knows_project(&self, name: &str) -> bool {
        self.core
            .store()
            .read(ops::list_projects)
            .unwrap()
            .iter()
            .any(|p| p.name == name)
    }

    /// A record this device's key signs.
    fn signs(&self, kind: RecordKind, about: &str, role: DeviceRole) -> Signed {
        let record = Signed::new(kind, about, role, "New one", &self.id(), 1);
        let signed = self.mesh.sign(&record.message()).unwrap();
        record.sign_with(&signed.certificate, &signed.signature)
    }

    /// Writes records into the log as a hacked device would, unchecked.
    async fn plant(&self, records: Vec<Signed>) {
        self.core
            .store()
            .write(move |ctx| {
                for record in &records {
                    ctx.local_op(
                        EntityKind::ToolMark,
                        uuid::Uuid::new_v4(),
                        "signed",
                        serde_json::to_value(record).unwrap(),
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn restart(self, net: &MemoryNetwork) -> Peer {
        let (keys, dir, name) = (self.keys.clone(), self.dir.clone(), self.name);
        self.core.shutdown().await;
        drop(self);
        start(net, name, keys, dir).await
    }
}

#[track_caller]
fn eventually(mut done: impl AsyncFnMut() -> bool) -> impl Future<Output = ()> {
    let at = std::panic::Location::caller();
    async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !done().await {
            assert!(tokio::time::Instant::now() < deadline, "timed out: {at}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

/// A server and a Mac, which pasted the server's link.
async fn two(net: &MemoryNetwork) -> (Peer, Peer) {
    let server = peer(net, "Server").await;
    let mac = peer(net, "Mac").await;
    mac.core.pair(&server.link()).await.unwrap();
    assert_eq!(mac.state().await, GroupState::Member, "the first screen");
    joined(&server.core).await;
    (server, mac)
}

/// And a phone that paired with the server, let in on the Mac.
async fn three(net: &MemoryNetwork) -> (Peer, Peer, Peer) {
    let (server, mac) = two(net).await;
    let phone = peer(net, "Phone").await;
    phone.core.pair(&server.link()).await.unwrap();
    let_in(&mac.core, &phone.core).await;
    for device in [&server, &mac] {
        eventually(async || {
            device.catch_up().await;
            device.accepts(&phone)
        })
        .await;
    }
    (server, mac, phone)
}

/// Gives the devices time and syncs, then checks that none accepts `key`.
async fn nobody_accepts(devices: &[&Peer], key: &str) {
    for _ in 0..3 {
        for device in devices {
            device.catch_up().await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for device in devices {
        let id = key.to_owned();
        let standing = device
            .core
            .store()
            .read(move |conn| devices::standing(conn, &id))
            .unwrap();
        assert_ne!(standing, Standing::Paired, "{} accepts it", device.name);
        assert!(
            !device
                .mesh
                .trust()
                .is_pinned(&DeviceId::from_hex(key).unwrap())
        );
    }
}

/// A device paired through the server waits until the user says yes on one
/// with a screen. Until then it gets nothing but that device's name, also
/// when it asks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_paired_through_the_server_waits_for_a_screen() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    mac.core.create_project("Secret plans").await.unwrap();
    eventually(async || server.knows_project("Secret plans")).await;

    let phone = peer(&net, "Phone").await;
    phone.core.pair(&server.link()).await.unwrap();
    let GroupState::Waiting { on, code } = phone.state().await else {
        panic!("{:?}", phone.state().await);
    };
    assert_eq!(on, ["Mac"], "only the devices that can say yes");
    for refused in [
        phone.client(&server).status().await.map(drop),
        phone
            .client(&server)
            .sync(phone.core.store())
            .await
            .map(drop),
        phone
            .client(&server)
            .app(serde_json::json!({"type": "mirrorHeads"}))
            .await
            .map(drop),
    ] {
        assert!(
            matches!(refused, Err(ProtocolError::NotAccepted)),
            "{refused:?}"
        );
    }
    let known = phone.core.store().read(accepted::group).unwrap();
    assert_eq!(known.len(), 1, "no list of devices: {known:?}");
    assert!(!phone.knows_project("Secret plans"));

    // The server shows it, and can't approve it.
    let on_server = shown(&server.core, &code).await;
    assert!(!on_server.can_approve);
    server
        .core
        .approve_device(&on_server.id, true)
        .await
        .unwrap_err();
    // The Mac shows the same code, the name and who paired it.
    let device = shown(&mac.core, &code).await;
    assert_eq!(
        (
            device.name.as_str(),
            device.introduced_by.as_str(),
            device.has_screen,
            device.can_approve
        ),
        ("Phone", "Server", true, true)
    );
    // Only as it was shown: not in another role.
    mac.core
        .approve_device(&device.id, false)
        .await
        .unwrap_err();
    assert!(mac.core.approve_device(&device.id, true).await.unwrap());
    joined(&phone.core).await;
    eventually(async || {
        phone.catch_up().await;
        phone.knows_project("Secret plans") && mac.waiting().await.is_empty()
    })
    .await;
    assert!(phone.accepts(&mac) && mac.accepts(&phone));
}

/// The device that ran the pairing can't be the second one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_introducer_cant_approve_its_own_device() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    let laptop = peer(&net, "Laptop").await;
    mac.core.pair(&laptop.link()).await.unwrap();
    assert!(matches!(laptop.state().await, GroupState::Waiting { .. }));
    let shown_here = mac.waiting().await;
    assert_eq!(shown_here.len(), 1);
    assert!(!shown_here[0].can_approve);
    mac.core
        .approve_device(&laptop.id(), true)
        .await
        .unwrap_err();

    // Attack: it signs the approval anyway.
    mac.plant(vec![mac.signs(
        RecordKind::Approve,
        &laptop.id(),
        DeviceRole::Screen,
    )])
    .await;
    nobody_accepts(&[&server, &mac, &phone], &laptop.id()).await;
    let_in(&phone.core, &laptop.core).await;
    eventually(async || {
        server.catch_up().await;
        server.accepts(&laptop) && mac.accepts(&laptop)
    })
    .await;
}

/// The waiting device names only devices where the user can say yes: not
/// the one that paired it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_device_names_only_devices_that_can_say_yes() {
    let net = MemoryNetwork::new();
    let (_server, _mac, phone) = three(&net).await;
    let tablet = peer(&net, "Tablet").await;
    tablet.core.pair(&phone.link()).await.unwrap();
    let state = tablet.state().await;
    assert!(
        matches!(&state, GroupState::Waiting { on, .. } if on == &["Mac"]),
        "{state:?}"
    );
}

/// Attack: a hacked server introduces a key of its own and tries every way
/// to make up the Mac's approval.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hacked_server_cant_make_up_an_approval() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    // The Mac really approved a phone: that approval is in the log.
    let phone = peer(&net, "Phone").await;
    phone.core.pair(&server.link()).await.unwrap();
    let_in(&mac.core, &phone.core).await;
    let (key, role) = (phone.id(), DeviceRole::Screen);
    let real = mac
        .core
        .store()
        .read(move |conn| accepted::proofs_about(conn, &key))
        .unwrap()
        .into_iter()
        .find(|r| r.kind == RecordKind::Approve)
        .unwrap();
    assert_eq!(real.signer, mac.id());

    let evil = DeviceIdentity::generate().unwrap().id().to_hex();
    let introduced = server.signs(RecordKind::Introduce, &evil, role);
    // Its own approval.
    let own = server.signs(RecordKind::Approve, &evil, role);
    // Its own signature under the Mac's name, with its or the Mac's
    // certificate.
    let mut renamed = own.clone();
    renamed.signer = mac.id();
    let mut forged = renamed.clone();
    forged.cert.clone_from(&real.cert);
    // The Mac's approval of the phone, for the other key.
    let mut pasted = real.clone();
    pasted.key.clone_from(&evil);
    // An introduction the Mac signed for the server, as an approval.
    let mut retyped = mac.signs(RecordKind::Introduce, &evil, role);
    retyped.kind = RecordKind::Approve;
    // The Mac's approval as a server, as one with a screen.
    let mut promoted = mac.signs(RecordKind::Approve, &evil, DeviceRole::Server);
    promoted.role = role;
    // Dated back and ahead.
    let mut early = own.clone();
    early.at_ms = 0;
    let mut late = renamed.clone();
    late.at_ms = u64::from(u32::MAX) * 1_000;
    server
        .plant(vec![
            introduced, own, renamed, forged, pasted, retyped, promoted, early, late, real,
        ])
        .await;
    let code = accepted::short_code(&evil);
    // It only ever waits.
    shown(&phone.core, &code).await;
    nobody_accepts(&[&server, &mac, &phone], &evil).await;

    // Nor with the approval of a second server.
    let second = peer(&net, "Server two").await;
    mac.core.pair(&second.link()).await.unwrap();
    let_in(&phone.core, &second.core).await;
    second
        .plant(vec![second.signs(RecordKind::Approve, &evil, role)])
        .await;
    nobody_accepts(&[&server, &second, &mac, &phone], &evil).await;

    // Nor does a stranger the server lets in on its own get anything from
    // the others.
    let hex = evil.clone();
    server
        .core
        .store()
        .write(move |ctx| ctx.accept_device(&hex, Some(role), "Evil", false))
        .await
        .unwrap();
    nobody_accepts(&[&mac, &phone], &evil).await;
}

/// Two devices that each have others stay apart, and neither trusts the
/// other afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_groups_dont_merge() {
    let net = MemoryNetwork::new();
    let (_server, mac) = two(&net).await;
    let other_server = peer(&net, "Server two").await;
    let other_mac = peer(&net, "Other Mac").await;
    other_mac.core.pair(&other_server.link()).await.unwrap();
    joined(&other_server.core).await;

    let refused = mac.core.pair(&other_server.link()).await.unwrap_err();
    assert!(
        refused.to_string().contains("already belong to a group"),
        "{refused}"
    );
    assert!(!mac.accepts(&other_server) && !other_server.accepts(&mac));
    eventually(async || {
        mac.mesh.trust().waiting().is_empty() && other_server.mesh.trust().waiting().is_empty()
    })
    .await;
    assert_eq!(mac.state().await, GroupState::Member);
    assert!(mac.waiting().await.is_empty() && other_mac.waiting().await.is_empty());
    assert!(mac.client(&other_server).status().await.is_err());

    // Two servers have nobody to say yes.
    let (a, b) = (
        peer(&net, "Server three").await,
        peer(&net, "Server four").await,
    );
    let refused = a.core.pair(&b.link()).await.unwrap_err();
    assert!(refused.to_string().contains("with a screen"), "{refused}");
    assert_eq!(a.state().await, GroupState::Alone);
}

/// Two devices join at the same moment through two others.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_devices_join_at_the_same_moment() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    let (laptop, tablet) = (peer(&net, "Laptop").await, peer(&net, "Tablet").await);
    let (to_server, to_mac) = (server.link(), mac.link());
    let (a, b) = tokio::join!(laptop.core.pair(&to_server), tablet.core.pair(&to_mac));
    a.unwrap();
    b.unwrap();
    tokio::join!(
        let_in(&mac.core, &laptop.core),
        let_in(&phone.core, &tablet.core)
    );
    let all = [&server, &mac, &phone, &laptop, &tablet];
    eventually(async || {
        for device in all {
            device.catch_up().await;
        }
        all.iter()
            .all(|a| all.iter().all(|b| a.id() == b.id() || a.accepts(b)))
    })
    .await;
}

/// A waiting device goes on waiting after a restart, on both sides.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waiting_survives_a_restart() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    let phone = peer(&net, "Phone").await;
    phone.core.pair(&server.link()).await.unwrap();
    let before = phone.state().await;
    assert!(matches!(before, GroupState::Waiting { .. }));
    let phone = phone.restart(&net).await;
    let server = server.restart(&net).await;
    assert_eq!(phone.state().await, before);
    assert!(matches!(
        phone.client(&server).status().await,
        Err(ProtocolError::NotAccepted)
    ));
    // The restart can interrupt the sync that carries the introduction.
    // Fetch it now instead of waiting for the next minute's sync.
    mac.client(&server).sync(mac.core.store()).await.unwrap();
    let_in(&mac.core, &phone.core).await;
    assert!(phone.accepts(&mac));
}

/// Check the first handshake boundary itself, before the background
/// task has a chance to repair an incomplete trust store.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_server_restores_waits_and_removals_before_listening() {
    let net = MemoryNetwork::new();
    let (server, _mac) = two(&net).await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    server.core.unpair(&laptop.id()).await.unwrap();
    let phone = peer(&net, "Phone").await;
    phone.core.pair(&server.link()).await.unwrap();
    let gate = Arc::new(PinGate {
        check_at_listen: Some((phone.mesh.local_id(), laptop.mesh.local_id())),
        ..Default::default()
    });
    let (keys, dir) = (server.keys.clone(), server.dir.clone());
    server.core.shutdown().await;
    drop(server);
    let _server = start_with(&net, "Server", keys, dir, Some(gate.clone())).await;
    assert!(gate.events().contains(&"listen"));
}

/// Devices that trusted each other before approvals stay, say once what
/// they are, and can then approve others.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn devices_paired_before_approvals_stay_and_can_approve() {
    let net = MemoryNetwork::new();
    let names = ["Server", "Mac", "Phone"];
    let mut made = Vec::new();
    for _ in names {
        let keys = Arc::new(MemorySecretStore::new());
        let id = DeviceIdentity::load_or_create(keys.as_ref()).unwrap().id();
        made.push((keys, Arc::new(tempfile::tempdir().unwrap()), id.to_hex()));
    }
    // As they were saved: the Mac and the phone each with the server only.
    for (n, with) in [(0, vec![1, 2]), (1, vec![0]), (2, vec![0])] {
        let peers = Peers {
            pinned: with.iter().map(|i: &usize| made[*i].2.clone()).collect(),
            ..Peers::default()
        };
        peers.save(&made[n].1.path().join("peers.json")).unwrap();
    }
    let mut peers = Vec::new();
    for (name, (keys, dir, _)) in names.iter().zip(made) {
        peers.push(start(&net, name, keys, dir).await);
    }
    let [server, mac, phone] = <[Peer; 3]>::try_from(peers).ok().unwrap();
    assert!(server.accepts(&mac) && server.accepts(&phone) && mac.accepts(&server));
    let roles = |peer: &Peer| {
        let group = peer.core.store().read(accepted::group).unwrap();
        group.iter().filter(|d| d.role.is_some()).count()
    };
    eventually(async || {
        for device in [&server, &mac, &phone] {
            device.catch_up().await;
        }
        roles(&server) == 3 && roles(&mac) == 2
    })
    .await;

    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    nobody_accepts(&[&server, &mac, &phone], &laptop.id()).await;
    let_in(&mac.core, &laptop.core).await;
}

/// A removed device says which device removed it, whether it was in or
/// still waiting, and gets nothing more.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_device_says_who_removed_it() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    // It's connected to the server, which hears of it from the Mac.
    phone.catch_up().await;
    mac.core.unpair(&phone.id()).await.unwrap();
    let by_mac = GroupState::Removed {
        by: Some("Mac".into()),
    };
    eventually(async || {
        server.catch_up().await;
        phone.state().await == by_mac
    })
    .await;
    assert!(
        phone
            .client(&server)
            .sync(phone.core.store())
            .await
            .is_err()
    );

    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    assert!(matches!(laptop.state().await, GroupState::Waiting { .. }));
    shown(&mac.core, &accepted::short_code(&laptop.id())).await;
    server.core.unpair(&laptop.id()).await.unwrap();
    let by_server = GroupState::Removed {
        by: Some("Server".into()),
    };
    eventually(async || laptop.state().await == by_server).await;
    // A reply already on its way must no longer be able to put the
    // laptop back into Waiting or admit it through the old pairing.
    assert!(!laptop.mesh.trust().is_waiting(&server.mesh.local_id()));
    // Nobody can approve it any more.
    eventually(async || {
        mac.catch_up().await;
        mac.waiting().await.is_empty()
    })
    .await;
    mac.core
        .approve_device(&laptop.id(), true)
        .await
        .unwrap_err();
}

/// A waiting device turned down on one it isn't connected to hears it from
/// the one that paired it. If it was away then, that one refuses it later,
/// and it stops waiting.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_turned_down_elsewhere_stops_waiting() {
    let net = MemoryNetwork::new();
    let (server, mac, _phone) = three(&net).await;
    for away in [false, true] {
        let laptop = peer(&net, "Laptop").await;
        laptop.core.pair(&server.link()).await.unwrap();
        assert!(matches!(laptop.state().await, GroupState::Waiting { .. }));
        shown(&mac.core, &accepted::short_code(&laptop.id())).await;
        net.set_online(laptop.mesh.local_id(), !away);
        mac.core.unpair(&laptop.id()).await.unwrap();
        eventually(async || {
            server.catch_up().await;
            server.waiting().await.is_empty()
                && !Network::waiting(&server.mesh).contains(&laptop.mesh.local_id())
        })
        .await;
        net.set_online(laptop.mesh.local_id(), true);
        let removed = GroupState::Removed {
            by: (!away).then(|| "Mac".into()),
        };
        eventually(async || laptop.state().await == removed).await;
    }
}

/// A device whose key is gone (a reset Keychain) starts over with its new
/// one: it trusts nobody by its old list, isn't its own other device, and
/// gets back in like any new device.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_lost_its_key_starts_over() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    let old = phone.id();
    let (dir, name) = (phone.dir.clone(), phone.name);
    phone.core.shutdown().await;
    drop(phone);
    let phone = start(&net, name, Arc::default(), dir).await;
    assert_ne!(phone.id(), old);
    assert_eq!(phone.state().await, GroupState::Alone);
    assert!(phone.mesh.trust().pinned().is_empty());
    nobody_accepts(&[&phone], &server.id()).await;
    nobody_accepts(&[&phone], &old).await;

    phone.core.pair(&server.link()).await.unwrap();
    assert!(matches!(phone.state().await, GroupState::Waiting { .. }));
    let_in(&mac.core, &phone.core).await;
    assert!(server.accepts(&mac) && mac.accepts(&server), "no removal");
}

/// What a joining device says that others signed about it, as it says it.
fn join_info(name: &str, records: Vec<Signed>) -> aitvaras_peer::JoinInfo {
    aitvaras_peer::JoinInfo {
        role: DeviceRole::Screen,
        name: name.into(),
        grouped: false,
        accepts: false,
        approvers: Vec::new(),
        records,
        yours: Vec::new(),
        group: Vec::new(),
    }
}

/// A waiting device can't bring an approval it made up itself: the device
/// it paired with checks each record it carries.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_device_cant_carry_a_forged_approval() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    assert!(matches!(laptop.state().await, GroupState::Waiting { .. }));
    // "The Mac approved me", signed with the laptop's own key.
    let record = Signed::new(
        RecordKind::Approve,
        &laptop.id(),
        DeviceRole::Screen,
        "Laptop",
        &mac.id(),
        1,
    );
    let signed = laptop.mesh.sign(&record.message()).unwrap();
    let forged = record.sign_with(&signed.certificate, &signed.signature);
    let _ = laptop
        .client(&server)
        .join(join_info("Laptop", vec![forged]))
        .await;
    nobody_accepts(&[&server, &mac], &laptop.id()).await;
}

/// The key of a removed device signs nothing that counts from then on,
/// also when another device brings it later: a stolen phone can't let in a
/// key through a leaked link.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_device_cant_approve_afterwards() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    let evil = peer(&net, "Evil").await;
    let approval = phone.signs(RecordKind::Approve, &evil.id(), DeviceRole::Screen);
    mac.core.unpair(&phone.id()).await.unwrap();
    eventually(async || {
        server.catch_up().await;
        server.standing(&phone) == Standing::Removed
    })
    .await;
    evil.core.pair(&server.link()).await.unwrap();
    let _ = evil
        .client(&server)
        .join(join_info("Evil", vec![approval]))
        .await;
    nobody_accepts(&[&server, &mac], &evil.id()).await;
}

/// A lost device is removed first; then the only one left is enough.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_removing_a_lost_device_the_last_screen_is_enough() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    net.set_online(phone.mesh.local_id(), false);
    let new = peer(&net, "New phone").await;
    mac.core.pair(&new.link()).await.unwrap();
    assert!(matches!(new.state().await, GroupState::Waiting { .. }));
    mac.core.unpair(&phone.id()).await.unwrap();
    joined(&new.core).await;
    eventually(async || {
        server.catch_up().await;
        server.accepts(&new)
    })
    .await;
}

/// A server with a new key, between two devices that only connect out:
/// each of them knows the other, and neither can reach it to approve. The
/// user pairs the server with both, which is the OK on two devices.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pairing_a_server_on_both_screens_is_enough() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    net.set_listening(mac.mesh.local_id(), false);
    net.set_listening(phone.mesh.local_id(), false);
    let old = server.id();
    assert!(server.core.prepare_pairing(true).await.unwrap());
    assert_ne!(server.id(), old);
    mac.core.pair(&server.link()).await.unwrap();
    assert!(matches!(server.state().await, GroupState::Waiting { .. }));
    assert!(!mac.accepts(&server), "one signature isn't enough");
    phone.core.pair(&server.link()).await.unwrap();
    joined(&server.core).await;
    eventually(async || mac.accepts(&server) && phone.accepts(&server)).await;
    assert!(server.accepts(&mac) && server.accepts(&phone));
}

/// A key planted with every signature a hacked device can make itself,
/// before it's removed, doesn't come in afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_planted_before_a_removal_stays_out() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    let evil = DeviceIdentity::generate().unwrap().id().to_hex();
    phone
        .plant(vec![
            phone.signs(RecordKind::Introduce, &evil, DeviceRole::Screen),
            phone.signs(RecordKind::Approve, &evil, DeviceRole::Screen),
        ])
        .await;
    let code = accepted::short_code(&evil);
    phone.catch_up().await;
    shown(&mac.core, &code).await;
    mac.core.unpair(&phone.id()).await.unwrap();
    nobody_accepts(&[&server, &mac], &evil).await;
    assert!(mac.waiting().await.is_empty(), "nobody left introduced it");
}

/// Every device with a screen tells the user about one that waits, a new
/// one and a removed one, each once, also after a restart. A server tells
/// nothing, and a device that joins doesn't list the others as new.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn devices_with_a_screen_tell_about_new_and_removed_ones() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    mac.says("New device: \u{201c}Server\u{201d}").await;
    let phone = peer(&net, "Phone").await;
    phone.core.pair(&server.link()).await.unwrap();
    mac.says("\u{201c}Phone\u{201d} waits for your OK").await;
    let GroupState::Waiting { code, .. } = phone.state().await else {
        panic!("it doesn't wait");
    };
    let card = mac
        .notes
        .posted()
        .into_iter()
        .find(|n| n.kind == aitvaras_model::NotificationKind::NeedsYou)
        .unwrap();
    assert!(card.body.contains(&code), "{card:?}");
    assert!(
        card.body.contains("\u{201c}Server\u{201d}"),
        "who paired it: {card:?}"
    );
    assert_eq!(card.id, format!("device-waiting-{}", phone.id()));

    let_in(&mac.core, &phone.core).await;
    mac.says("New device: \u{201c}Phone\u{201d}").await;
    assert_eq!(phone.said(), Vec::<String>::new(), "it's the new one");

    // Said once, also after a restart; what happened meanwhile comes then.
    let count = mac.said().len();
    let (keys, dir) = (mac.keys.clone(), mac.dir.clone());
    mac.core.shutdown().await;
    net.set_online(mac.mesh.local_id(), false);
    drop(mac);
    server.core.unpair(&phone.id()).await.unwrap();
    phone.says("This device was removed").await;
    let mac = start(&net, "Mac", keys, dir).await;
    mac.says("\u{201c}Phone\u{201d} was removed").await;
    assert_eq!(mac.said().len(), 1, "{:?} after {count}", mac.said());
    let removal = mac.notes.posted().remove(0);
    assert!(
        removal.body.contains("on \u{201c}Server\u{201d}"),
        "{removal:?}"
    );
    assert_eq!(server.said(), Vec::<String>::new());
}

/// A phone that rests is told at once of a device that waits for its yes,
/// and where a device is reached now.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resting_device_hears_at_once_who_waits_and_where_others_are() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    mac.says("New device: \u{201c}Server\u{201d}").await;
    mac.core.set_resting(true);
    tokio::time::sleep(Duration::from_secs(2)).await;

    // Another device's: the server keeps its own up to date itself.
    let other = "ab".repeat(32);
    let addr: std::net::SocketAddr = "192.0.2.7:4711".parse().unwrap();
    let id = other.clone();
    server
        .core
        .store()
        .write(move |ctx| ctx.record_addrs(&id, &[addr]))
        .await
        .unwrap();
    // Nothing here syncs for the Mac, which would hide it.
    eventually(async || {
        let known = |conn: &_| devices::addresses(conn, &other);
        mac.core.store().read(known).unwrap() == [addr]
    })
    .await;

    let phone = peer(&net, "Phone").await;
    phone.core.pair(&server.link()).await.unwrap();
    let waits = "\u{201c}Phone\u{201d} waits for your OK";
    eventually(async || mac.said().iter().any(|t| t == waits)).await;
}

#[derive(Default)]
struct Groups(std::sync::Mutex<Vec<GroupView>>);

impl GroupListener for Groups {
    fn on_patches(&self, patches: Vec<GroupPatch>) {
        for GroupPatch::Reset { group } in patches {
            self.0.lock().unwrap().push(group);
        }
    }
}

impl Groups {
    fn last(&self) -> Option<GroupView> {
        self.0.lock().unwrap().last().cloned()
    }
}

/// The screen a device kept up to date shows what a fresh one loads.
async fn in_step(live: &Groups, device: &Peer) {
    eventually(async || {
        let fresh = Arc::new(Groups::default());
        let subscription = device.core.subscribe_group(fresh.clone());
        eventually(async || fresh.last().is_some()).await;
        subscription.close().await;
        live.last() == fresh.last()
    })
    .await;
}

/// The group screen follows every step: alone, a link out, waiting, in, and
/// removed; and the approving device's shows the card come and go.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_group_screen_follows_every_step() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    let phone = peer(&net, "Phone").await;
    let (on_mac, on_phone) = (Arc::new(Groups::default()), Arc::new(Groups::default()));
    let _mac = mac.core.subscribe_group(on_mac.clone());
    let _phone = phone.core.subscribe_group(on_phone.clone());
    let is = async |screen: &Groups, what: &dyn Fn(&GroupView) -> bool| {
        let done = eventually(async || screen.last().is_some_and(|g| what(&g)));
        if tokio::time::timeout(Duration::from_secs(15), done)
            .await
            .is_err()
        {
            panic!("it shows {:#?}", screen.last());
        }
    };
    is(&on_phone, &|g| g.state == GroupState::Alone).await;
    is(&on_mac, &|g| {
        g.state == GroupState::Member && !g.pairing_open
    })
    .await;

    // A link shows as open until it's closed, and is dead then.
    let closed = mac.core.open_pairing().await.unwrap();
    is(&on_mac, &|g| g.pairing_open).await;
    mac.core.close_pairing();
    is(&on_mac, &|g| !g.pairing_open).await;
    phone.core.pair(&closed.link).await.unwrap_err();
    // Another one replaces it, and it closes once it's used.
    let first = mac.core.open_pairing().await.unwrap();
    let second = mac.core.open_pairing().await.unwrap();
    assert!(!format!("{second:?}").contains(&second.link), "a secret");
    phone.core.pair(&first.link).await.unwrap_err();
    is(&on_mac, &|g| g.pairing_open).await;
    phone.core.pair(&second.link).await.unwrap();
    is(&on_mac, &|g| !g.pairing_open).await;
    in_step(&on_mac, &mac).await;

    // The Mac paired it, and there is no other screen: it's in.
    joined(&phone.core).await;
    is(&on_phone, &|g| g.state == GroupState::Member).await;
    is(&on_mac, &|g| g.waiting.is_empty()).await;

    // A third one waits for the one that didn't pair it, which the others
    // name.
    let tablet = peer(&net, "Tablet").await;
    let on_tablet = Arc::new(Groups::default());
    let _tablet = tablet.core.subscribe_group(on_tablet.clone());
    let link = phone.core.open_pairing().await.unwrap();
    tablet.core.pair(&link.link).await.unwrap();
    is(
        &on_tablet,
        &|g| matches!(&g.state, GroupState::Waiting { on, .. } if on == &["Mac"]),
    )
    .await;
    is(&on_phone, &|g| {
        g.waiting
            .iter()
            .any(|w| !w.can_approve && w.approve_on == ["Mac"])
    })
    .await;
    eventually(async || {
        mac.catch_up().await;
        on_mac
            .last()
            .is_some_and(|g| g.waiting.iter().any(|w| w.can_approve))
    })
    .await;
    in_step(&on_mac, &mac).await;
    in_step(&on_tablet, &tablet).await;

    // Turned down: it shows where.
    mac.core.unpair(&tablet.id()).await.unwrap();
    is(&on_mac, &|g| g.waiting.is_empty()).await;
    eventually(async || {
        phone.catch_up().await;
        on_phone.last().is_some_and(|g| g.waiting.is_empty())
    })
    .await;
    in_step(&on_phone, &phone).await;
    drop(server);
}

#[derive(Default)]
struct Rows(std::sync::Mutex<Vec<DeviceRow>>);

impl DevicesListener for Rows {
    fn on_patches(&self, patches: Vec<DevicesPatch>) {
        for DevicesPatch::Reset { devices } in patches {
            *self.0.lock().unwrap() = devices;
        }
    }
}

/// Two devices that can't reach each other stay in each other's list with
/// their names, and say which server they sync through.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn devices_out_of_reach_stay_listed_with_the_server_between_them() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    net.set_listening(mac.mesh.local_id(), false);
    let phone = peer(&net, "Phone").await;
    net.set_listening(phone.mesh.local_id(), false);
    phone.core.pair(&server.link()).await.unwrap();
    let_in(&mac.core, &phone.core).await;
    let rows = Arc::new(Rows::default());
    let _rows = phone.core.subscribe_devices(rows.clone());
    let row = |name: &str| {
        let rows = rows.0.lock().unwrap();
        rows.iter().find(|r| r.name == name).cloned()
    };
    eventually(async || {
        row("Mac").is_some_and(|r| {
            r.link == DeviceLink::Offline
                && r.has_screen == Some(true)
                && r.syncs_through.as_deref() == Some("Server")
        })
    })
    .await;
    eventually(async || row("Server").is_some_and(|r| r.link == DeviceLink::Online)).await;
    assert_eq!(row("Server").unwrap().syncs_through, None);
    let others = rows.0.lock().unwrap().len();
    assert_eq!(others, 2, "nothing hidden");
}

/// A device that doesn't belong to the user's devices yet forgets on
/// itself only: it unpairs the device it paired with while it waits, pairs
/// again elsewhere and is let in, and removes nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_stopped_waiting_removes_nobody_later() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    assert!(matches!(laptop.state().await, GroupState::Waiting { .. }));
    laptop.core.unpair(&server.id()).await.unwrap();
    assert_eq!(laptop.state().await, GroupState::Alone);

    laptop.core.pair(&mac.link()).await.unwrap();
    let_in_by_any(&[&mac.core, &server.core], &laptop.core).await;
    for device in [&server, &mac, &laptop] {
        eventually(async || {
            device.catch_up().await;
            device.accepts(&laptop)
        })
        .await;
    }
    for device in [&mac, &laptop] {
        device.catch_up().await;
        assert!(device.accepts(&server), "the server was removed");
    }
    assert_eq!(server.state().await, GroupState::Member);
}

/// The same while it stays paired: what it removed while it waited doesn't
/// count once it's let in, and what it removes after does, at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_removals_made_after_being_let_in_count() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    assert!(matches!(laptop.state().await, GroupState::Waiting { .. }));
    laptop.core.unpair(&phone.id()).await.unwrap();
    let_in(&mac.core, &laptop.core).await;
    for device in [&server, &mac, &phone, &laptop] {
        device.catch_up().await;
    }
    for device in [&server, &mac, &laptop] {
        assert!(device.accepts(&phone), "the phone was removed");
    }

    laptop.core.unpair(&phone.id()).await.unwrap();
    for device in [&server, &mac] {
        eventually(async || {
            device.catch_up().await;
            device.standing(&phone) == Standing::Removed
        })
        .await;
    }
}

/// A server with a new key that waits removes nobody either (`aitvarasd
/// unpair` is the same core call).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_server_removes_nobody() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    net.set_listening(mac.mesh.local_id(), false);
    net.set_listening(phone.mesh.local_id(), false);
    assert!(server.core.prepare_pairing(true).await.unwrap());
    mac.core.pair(&server.link()).await.unwrap();
    assert!(matches!(server.state().await, GroupState::Waiting { .. }));
    server.core.unpair(&phone.id()).await.unwrap();
    phone.core.pair(&server.link()).await.unwrap();
    joined(&server.core).await;
    eventually(async || mac.accepts(&server) && phone.accepts(&server)).await;
    for device in [&server, &mac, &phone] {
        device.catch_up().await;
    }
    for device in [&server, &mac] {
        assert!(device.accepts(&phone), "the phone was removed");
    }
}

/// A device that was removed itself doesn't belong either: what it
/// removes after that doesn't count once it's let in again with a new key.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_device_removes_nobody_when_let_in_again() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    mac.core.unpair(&server.id()).await.unwrap();
    eventually(async || matches!(server.state().await, GroupState::Removed { .. })).await;
    server.core.unpair(&phone.id()).await.unwrap();
    assert!(server.core.prepare_pairing(true).await.unwrap());
    mac.core.pair(&server.link()).await.unwrap();
    let_in(&phone.core, &server.core).await;
    for device in [&server, &mac, &phone] {
        device.catch_up().await;
    }
    for device in [&server, &mac] {
        device.catch_up().await;
        assert!(device.accepts(&phone), "the phone was removed");
    }
}

/// A device that doesn't belong any more forgets a key that waits there
/// too: it isn't offered again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forgotten_waiting_key_stops_waiting() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    let second = peer(&net, "Server 2").await;
    second.core.pair(&server.link()).await.unwrap();
    eventually(async || !server.waiting().await.is_empty()).await;
    server.core.unpair(&mac.id()).await.unwrap();
    server.core.unpair(&second.id()).await.unwrap();
    assert!(server.waiting().await.is_empty());
}

/// A server whose last screen was unpaired, and right after it a laptop that
/// still waited there.
async fn left_alone(net: &MemoryNetwork) -> (Peer, Peer) {
    let (server, mac) = two(net).await;
    let laptop = peer(net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    eventually(async || !server.waiting().await.is_empty()).await;
    // Both as `unpair` does it, in one write: a round between the two lets
    // the laptop in, and then `unpair` says so instead of Ok.
    server.mesh.revoke(&laptop.mesh.local_id());
    let (gone, forgotten) = (mac.id(), laptop.id());
    let store = server.core.store();
    let unpaired = store.write(move |ctx| {
        ctx.record_removed(&gone)?;
        ctx.set_forgotten(&forgotten, true)
    });
    unpaired.await.unwrap();
    (server, laptop)
}

/// What the server said for a device before it was unpaired doesn't let it
/// in again, also after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unpaired_key_stays_out_of_a_server_left_alone() {
    let net = MemoryNetwork::new();
    let (mut server, laptop) = left_alone(&net).await;
    let id = laptop.mesh.local_id();
    for round in 0..50 {
        if round == 25 {
            server = server.restart(&net).await;
        }
        assert!(!server.accepts(&laptop), "let in again");
        assert!(!server.mesh.trust().is_pinned(&id), "trusted again");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A device that asks just as it's unpaired gets no answer: a server alone by
/// then would say it has no group, and the device would start one with it
/// that the server knows nothing of, and could pair nowhere else.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_unpaired_as_it_asks_joins_nothing() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    let laptop = peer(&net, "Laptop").await;
    let store = server.core.store().clone();
    // The server's writes stand still, with the unpair next in line.
    let (go, held) = std::sync::mpsc::channel::<()>();
    let held = store.write_queued(move |_| {
        let _ = held.recv_timeout(Duration::from_secs(10));
        Ok(())
    });
    let held = held.unwrap();
    let (gone, forgotten) = (mac.id(), laptop.id());
    let unpaired = store.write_queued(move |ctx| {
        ctx.record_removed(&gone)?;
        ctx.set_forgotten(&forgotten, true)
    });
    let unpaired = unpaired.unwrap();
    let (core, link) = (laptop.core.clone(), server.link());
    let asks = tokio::spawn(async move { core.pair(&link).await });
    eventually(async || {
        server
            .mesh
            .trust()
            .waiting()
            .contains(&laptop.mesh.local_id())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    server.mesh.revoke(&laptop.mesh.local_id());
    go.send(()).unwrap();
    held.await.unwrap();
    unpaired.await.unwrap();
    assert!(asks.await.unwrap().is_err(), "it got an answer");
    assert!(!laptop.accepts(&server) && !server.accepts(&laptop));
    assert_ne!(laptop.state().await, GroupState::Member);
}

/// The unpaired device still has a copy of what the server signed. Shown to
/// another device, it doesn't count as a second device's word: a yes is
/// needed there, as for any new one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unpaired_device_cant_bring_back_its_introduction() {
    let net = MemoryNetwork::new();
    let (server, laptop) = left_alone(&net).await;
    let phone = peer(&net, "Phone").await;
    phone.core.pair(&server.link()).await.unwrap();
    eventually(async || server.accepts(&phone) && phone.accepts(&server)).await;
    let tablet = peer(&net, "Tablet").await;
    tablet.core.pair(&server.link()).await.unwrap();
    let_in(&phone.core, &tablet.core).await;
    for device in [&server, &phone, &tablet, &phone] {
        device.catch_up().await;
    }
    phone.core.pair(&laptop.link()).await.unwrap();
    nobody_accepts(&[&server, &phone, &tablet], &laptop.id()).await;
    eventually(async || {
        tablet.catch_up().await;
        !tablet.waiting().await.is_empty()
    })
    .await;
    let_in(&tablet.core, &laptop.core).await;
}

/// A key forgotten on a device counts again once it pairs there again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forgotten_key_paired_again_is_trusted_again() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    eventually(async || !server.waiting().await.is_empty()).await;
    server.core.unpair(&mac.id()).await.unwrap();
    // The server is alone now, so an ask of the laptop's just then lets it
    // in as the first screen. The server says so, and the user removes it
    // again.
    if let Err(e) = server.core.unpair(&laptop.id()).await {
        assert!(e.to_string().contains("was let in just now"), "{e}");
        server.core.unpair(&laptop.id()).await.unwrap();
    }
    // The laptop is the first screen again.
    laptop.core.pair(&server.link()).await.unwrap();
    let id = laptop.mesh.local_id();
    eventually(async || server.accepts(&laptop) && server.mesh.trust().is_pinned(&id)).await;
}

/// A device that was told it was removed and then removes another one
/// there: that one stays cut off on it, also after the list of devices
/// changes again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_forgotten_on_a_removed_device_stays_forgotten() {
    let net = MemoryNetwork::new();
    let (_server, mac, phone) = three(&net).await;
    phone.core.unpair(&mac.id()).await.unwrap();
    eventually(async || matches!(mac.state().await, GroupState::Removed { .. })).await;
    mac.core.unpair(&phone.id()).await.unwrap();
    let phone_id = phone.mesh.local_id();
    // Any change to the devices brings the trusted keys in line again.
    mac.core
        .store()
        .write(|ctx| ctx.set_joining(None))
        .await
        .unwrap();
    for _ in 0..50 {
        assert!(!mac.mesh.trust().is_pinned(&phone_id), "trusted again");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let file = Peers::load(&mac.dir.path().join("peers.json"));
    assert!(!file.pinned.contains(&phone.id()), "saved as trusted again");
    // And the phone's key gets no answer from the Mac.
    let client = PeerClient::new(
        Arc::new(phone.mesh.clone()),
        mac.mesh.local_id(),
        Duration::from_secs(2),
    );
    assert!(client.status().await.is_err());
}

/// A device turned down while it waited, that then starts a group of its
/// own with a new device, can remove that one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_turned_down_can_remove_in_a_group_of_its_own() {
    let net = MemoryNetwork::new();
    let (server, _mac) = two(&net).await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    server.core.unpair(&laptop.id()).await.unwrap();
    eventually(async || matches!(laptop.state().await, GroupState::Removed { .. })).await;
    let tablet = peer(&net, "Tablet").await;
    laptop.core.pair(&tablet.link()).await.unwrap();
    eventually(async || laptop.accepts(&tablet) && tablet.accepts(&laptop)).await;
    laptop.core.unpair(&tablet.id()).await.unwrap();
    assert_eq!(laptop.standing(&tablet), Standing::Removed);
    laptop
        .core
        .store()
        .write(|ctx| ctx.set_joining(None))
        .await
        .unwrap();
    for _ in 0..25 {
        assert!(!laptop.mesh.trust().is_pinned(&tablet.mesh.local_id()));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A device whose own log says it was removed records no removal, also
/// when it never got the goodbye.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_its_log_calls_removed_removes_nobody() {
    let net = MemoryNetwork::new();
    let (server, _mac, phone) = three(&net).await;
    let me = server.id();
    server
        .core
        .store()
        .write(move |ctx| ctx.record_removed(&me))
        .await
        .unwrap();
    server.core.unpair(&phone.id()).await.unwrap();
    assert_ne!(server.standing(&phone), Standing::Removed);
}

/// Pairing with a device that was told it was removed joins nothing: its
/// list of devices is out of date, and it can't let anyone in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pairing_with_a_removed_device_joins_nothing() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    server.core.unpair(&mac.id()).await.unwrap();
    eventually(async || matches!(mac.state().await, GroupState::Removed { .. })).await;
    let tablet = peer(&net, "Tablet").await;
    assert!(tablet.core.pair(&mac.link()).await.is_err());
    assert!(!matches!(tablet.state().await, GroupState::Member));
    assert!(!tablet.accepts(&server) && !tablet.accepts(&mac));
    assert!(!mac.accepts(&tablet));
    // The other way round, the Mac pairs under a new key, with nothing of
    // its old group.
    let laptop = peer(&net, "Laptop").await;
    let old = mac.id();
    mac.core.pair(&laptop.link()).await.unwrap();
    assert_ne!(mac.id(), old);
    assert!(!laptop.accepts(&server));
}

/// What a hacked device can do with a goodbye alone (D9): another device
/// shows "Removed" and removes nobody for the others, while every other
/// device still lists it. Pairing it again is the way out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_goodbye_without_a_removal_only_silences_the_device_it_reaches() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    let _ = phone.client(&mac).status().await;
    let _ = mac.client(&phone).status().await;
    phone.mesh.dismiss(&mac.mesh.local_id(), "Server");
    eventually(async || matches!(mac.state().await, GroupState::Removed { .. })).await;
    mac.core.unpair(&phone.id()).await.unwrap();
    for device in [&server, &mac] {
        device.catch_up().await;
    }
    assert!(server.accepts(&mac), "the others still list it");
    assert!(server.accepts(&phone), "its removal stayed on it");
    assert_eq!(server.standing(&phone), Standing::Paired);
}

/// A device told it was removed, by a goodbye alone, comes back by
/// pairing again: it gets a new key, which waits for the user's OK.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_told_it_was_removed_comes_back_by_pairing_again() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    let _ = phone.client(&mac).status().await;
    let _ = mac.client(&phone).status().await;
    let old = mac.id();
    phone.mesh.dismiss(&mac.mesh.local_id(), "Server");
    eventually(async || matches!(mac.state().await, GroupState::Removed { .. })).await;
    mac.core.pair(&server.link()).await.unwrap();
    assert_ne!(mac.id(), old, "a new key");
    assert!(matches!(mac.state().await, GroupState::Waiting { .. }));
}

/// A goodbye to every other device leaves each a way out: they pair with
/// each other again under new keys, and remove from then on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_goodbye_to_every_device_leaves_a_way_out() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    for other in [&server, &mac] {
        let _ = phone.client(other).status().await;
        let _ = other.client(&phone).status().await;
        phone.mesh.dismiss(&other.mesh.local_id(), "Phone");
    }
    for told in [&server, &mac] {
        eventually(async || matches!(told.state().await, GroupState::Removed { .. })).await;
    }
    assert!(server.core.prepare_pairing(true).await.unwrap());
    mac.core.pair(&server.link()).await.unwrap();
    eventually(async || mac.accepts(&server) && server.accepts(&mac)).await;
    assert!(matches!(mac.state().await, GroupState::Member));
    mac.core.unpair(&server.id()).await.unwrap();
    assert_eq!(mac.standing(&server), Standing::Removed);
}

/// A device that waited on one device but got into a group through
/// another isn't removed when the first one turns it down.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_down_after_joining_elsewhere_removes_nothing() {
    let net = MemoryNetwork::new();
    let (server, _mac) = two(&net).await;
    for away in [false, true] {
        let other = peer(&net, "Server 2").await;
        let laptop = peer(&net, "Laptop").await;
        laptop.core.pair(&server.link()).await.unwrap();
        assert!(matches!(laptop.state().await, GroupState::Waiting { .. }));
        laptop.core.pair(&other.link()).await.unwrap();
        eventually(async || laptop.accepts(&other)).await;
        // Turned down while it hears of it, or while it's away.
        let id = laptop.mesh.local_id();
        net.set_online(id, !away);
        server.core.unpair(&laptop.id()).await.unwrap();
        net.set_online(id, true);
        eventually(async || !matches!(laptop.state().await, GroupState::Waiting { .. })).await;
        assert_eq!(laptop.state().await, GroupState::Member, "away: {away}");
    }
}

/// Fields of the log that say a device was removed.
fn removals(peer: &Peer) -> usize {
    peer.core
        .store()
        .read(ops::all_ops)
        .unwrap()
        .iter()
        .filter(|op| op.field == "revokedMs" || op.field == "removedBy")
        .count()
}

/// Stop Waiting forgets the device it waited for on this one only: no
/// removal reaches the log, the others still show it waiting, and it can
/// pair again later.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_waiting_forgets_on_this_device_only() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    assert!(matches!(laptop.state().await, GroupState::Waiting { .. }));
    let before = removals(&laptop);
    laptop.core.stop_waiting().await.unwrap();
    assert_eq!(laptop.state().await, GroupState::Alone);
    assert!(!laptop.mesh.trust().is_pinned(&server.mesh.local_id()));
    let file = Peers::load(&laptop.dir.path().join("peers.json"));
    assert!(!file.pinned.contains(&server.id()), "saved as paired");
    assert_eq!(removals(&laptop), before, "a removal in the log");
    // The others never hear of it: it still waits there.
    for device in [&server, &mac] {
        device.catch_up().await;
        assert_ne!(device.standing(&laptop), Standing::Removed);
    }
    assert!(!server.waiting().await.is_empty());
    // And it can pair again: the Mac is the only screen, so it's in.
    laptop.core.pair(&mac.link()).await.unwrap();
    joined(&laptop.core).await;
}

/// A key it trusts already, and not only one it let in to wait, goes too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_waiting_forgets_a_device_it_already_trusts() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    let mac_id = mac.mesh.local_id();
    net.set_online(mac_id, false);
    laptop.mesh.trust().pin(mac_id);
    assert!(laptop.mesh.trust().is_pinned(&mac_id));
    laptop.core.stop_waiting().await.unwrap();
    assert!(!laptop.mesh.trust().is_pinned(&mac_id));
    assert_eq!(laptop.state().await, GroupState::Alone);
}

/// Paired with two of the user's devices, Stop Waiting leaves it waiting
/// on nobody: it forgets both, so neither can reach it, make it wait again
/// or bring it in, even when the user says yes where it still shows.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_waiting_forgets_every_device_it_paired_with() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    laptop.core.pair(&mac.link()).await.unwrap();
    assert!(matches!(laptop.state().await, GroupState::Waiting { .. }));
    let before = removals(&laptop);
    laptop.core.stop_waiting().await.unwrap();
    assert_eq!(laptop.state().await, GroupState::Alone);
    assert!(
        laptop.mesh.trust().pinned().is_empty(),
        "it still trusts a device it paired with"
    );
    let names = |ids: Vec<DeviceId>| {
        ids.iter()
            .map(|id| {
                [&server, &mac, &phone]
                    .iter()
                    .find(|d| d.mesh.local_id() == *id)
                    .map_or("other", |d| d.name)
            })
            .collect::<Vec<_>>()
    };
    assert!(
        laptop.mesh.trust().waiting().is_empty(),
        "lets {:?} connect",
        names(laptop.mesh.trust().waiting())
    );
    let file = Peers::load(&laptop.dir.path().join("peers.json"));
    assert!(file.pinned.is_empty(), "saved as paired");
    assert_eq!(removals(&laptop), before, "a removal in the log");
    assert!(laptop.core.stop_waiting().await.is_err(), "it still waits");

    // The user says yes on the phone, where it still shows: nothing
    // reaches the laptop, also once the devices it paired with have it.
    phone.catch_up().await;
    let code = accepted::short_code(&laptop.id());
    let device = shown(&phone.core, &code).await;
    assert!(
        phone
            .core
            .approve_device(&device.id, device.has_screen)
            .await
            .unwrap()
    );
    // Both have it and trust the laptop now; the laptop lets neither
    // connect, so neither can tell it, and it can't ask them.
    let laptop_id = laptop.mesh.local_id();
    for device in [&server, &mac] {
        eventually(async || {
            device.catch_up().await;
            device.accepts(&laptop) && device.mesh.trust().is_pinned(&laptop_id)
        })
        .await;
    }
    refuses_all(&laptop, &[&server, &mac]).await;
    // Also once everything that widens its trust ran again: a restart
    // loads what it trusts and brings it in line with its devices.
    let laptop = laptop.restart(&net).await;
    refuses_all(&laptop, &[&server, &mac]).await;
}

/// `device` is alone, trusts nobody and refuses a call from each of
/// `others`.
async fn refuses_all(device: &Peer, others: &[&Peer]) {
    for other in others {
        assert!(
            matches!(
                other.client(device).status().await,
                Err(ProtocolError::Mesh(aitvaras_mesh::MeshError::NotPaired(_)))
            ),
            "{} lets {} connect",
            device.name,
            other.name
        );
    }
    assert_eq!(device.state().await, GroupState::Alone);
    assert!(device.mesh.trust().pinned().is_empty());
    assert!(device.mesh.trust().waiting().is_empty());
}

/// Stop Waiting is refused, and changes nothing, on a device that doesn't
/// wait: alone, or in the group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_waiting_is_refused_unless_waiting() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    let alone = peer(&net, "Laptop").await;
    assert!(alone.core.stop_waiting().await.is_err());
    assert_eq!(alone.state().await, GroupState::Alone);
    let before = removals(&mac);
    assert!(mac.core.stop_waiting().await.is_err());
    assert_eq!(mac.state().await, GroupState::Member);
    assert!(mac.mesh.trust().is_pinned(&server.mesh.local_id()));
    assert_eq!(removals(&mac), before);
}

/// In a group through another device by now, it still forgets the one it
/// waited for: a later yes there doesn't bring that one into its group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_waiting_after_joining_elsewhere_forgets_the_one_it_waited_for() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    let other = peer(&net, "Server 2").await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    laptop.core.pair(&mac.link()).await.unwrap();
    let (server_id, mac_id) = (server.mesh.local_id(), mac.mesh.local_id());
    net.set_online(server_id, false);
    net.set_online(mac_id, false);
    laptop.core.pair(&other.link()).await.unwrap();
    eventually(async || laptop.accepts(&other)).await;
    assert!(matches!(laptop.state().await, GroupState::Waiting { .. }));
    // Somebody else waits for a yes in the laptop's own group, which has
    // two screens: a first one is let in at once.
    let old_tablet = peer(&net, "Old tablet").await;
    old_tablet.core.pair(&laptop.link()).await.unwrap();
    eventually(async || laptop.accepts(&old_tablet)).await;
    let tablet = peer(&net, "Tablet").await;
    tablet.core.pair(&laptop.link()).await.unwrap();
    let tablet_id = tablet.mesh.local_id();
    assert!(laptop.mesh.trust().is_waiting(&tablet_id));
    laptop.core.stop_waiting().await.unwrap();
    assert_eq!(laptop.state().await, GroupState::Member);
    let trust = laptop.mesh.trust();
    for id in [&server_id, &mac_id] {
        assert!(!trust.is_waiting(id) && !trust.is_pinned(id));
    }
    assert!(trust.is_waiting(&tablet_id));

    net.set_online(server_id, true);
    net.set_online(mac_id, true);
    let code = accepted::short_code(&laptop.id());
    eventually(async || {
        phone.catch_up().await;
        phone.waiting().await.iter().any(|w| w.code == code)
    })
    .await;
    let device = shown(&phone.core, &code).await;
    let _ = phone
        .core
        .approve_device(&device.id, device.has_screen)
        .await;
    for _ in 0..5 {
        for device in [&server, &mac, &phone, &laptop, &other] {
            device.catch_up().await;
        }
    }
    assert!(laptop.accepts(&other), "left its own group");
    assert!(!laptop.accepts(&server) && !laptop.accepts(&mac));
    assert!(!other.accepts(&server) && !other.accepts(&mac));
}

/// Stop Waiting forgets several devices, and only the first can be stored:
/// this one goes on waiting, so the user can stop it again. Without a group
/// of its own, and in another one by now.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_waiting_stored_in_part_goes_on_waiting() {
    for elsewhere in [false, true] {
        let net = MemoryNetwork::new();
        let (server, mac, _phone) = three(&net).await;
        let other = peer(&net, "Server 2").await;
        let laptop = peer(&net, "Laptop").await;
        laptop.core.pair(&server.link()).await.unwrap();
        laptop.core.pair(&mac.link()).await.unwrap();
        let asked = [server.mesh.local_id(), mac.mesh.local_id()];
        for id in asked {
            net.set_online(id, false);
        }
        if elsewhere {
            laptop.core.pair(&other.link()).await.unwrap();
            eventually(async || laptop.accepts(&other)).await;
        }
        let run = async |sql: &'static str| {
            let store = laptop.core.store().clone();
            store
                .write(move |ctx| Ok(ctx.conn().execute_batch(sql)?))
                .await
                .unwrap();
        };
        // The list of forgotten devices takes no second one.
        run("CREATE TRIGGER full BEFORE UPDATE ON meta \
             WHEN CAST(NEW.value AS TEXT) LIKE '[\"%\",\"%' \
             BEGIN SELECT RAISE(ABORT, 'full'); END; \
             CREATE TRIGGER full_too BEFORE INSERT ON meta \
             WHEN CAST(NEW.value AS TEXT) LIKE '[\"%\",\"%' \
             BEGIN SELECT RAISE(ABORT, 'full'); END;")
        .await;
        laptop.core.stop_waiting().await.unwrap_err();
        assert!(
            matches!(laptop.state().await, GroupState::Waiting { .. }),
            "elsewhere {elsewhere}"
        );
        run("DROP TRIGGER full; DROP TRIGGER full_too;").await;
        laptop.core.stop_waiting().await.unwrap();
        assert!(!matches!(laptop.state().await, GroupState::Waiting { .. }));
        for id in &asked {
            let trust = laptop.mesh.trust();
            assert!(!trust.is_waiting(id) && !trust.is_pinned(id));
        }
    }
}

/// A server with a new key that waits stops waiting the same way, and
/// removes nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_server_stops_waiting_and_removes_nobody() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    net.set_listening(mac.mesh.local_id(), false);
    net.set_listening(phone.mesh.local_id(), false);
    assert!(server.core.prepare_pairing(true).await.unwrap());
    mac.core.pair(&server.link()).await.unwrap();
    assert!(matches!(server.state().await, GroupState::Waiting { .. }));
    let before = removals(&server);
    server.core.stop_waiting().await.unwrap();
    assert_eq!(server.state().await, GroupState::Alone);
    assert!(!server.mesh.trust().is_pinned(&mac.mesh.local_id()));
    assert_eq!(removals(&server), before);
    for device in [&mac, &phone] {
        device.catch_up().await;
    }
    assert!(mac.accepts(&phone) && phone.accepts(&mac));
}

/// Holds `peer`'s store writer until the returned sender is dropped or
/// sends, so a write queued meanwhile runs only after what the test does.
async fn hold_writer(
    peer: &Peer,
) -> (
    std::sync::mpsc::Sender<()>,
    tokio::task::JoinHandle<Result<(), aitvaras_store::StoreError>>,
) {
    let (release, held) = std::sync::mpsc::channel::<()>();
    let (started, running) = tokio::sync::oneshot::channel::<()>();
    let store = peer.core.store().clone();
    let block = tokio::spawn(async move {
        store
            .write(move |_| {
                let _ = started.send(());
                let _ = held.recv();
                Ok(())
            })
            .await
    });
    running.await.unwrap();
    (release, block)
}

/// A pairing answer from the server that is stored after the user unpaired
/// it on the waiting laptop (`laptop`'s writer is held meanwhile) changes
/// nothing there. Returns once the laptop has handled it.
async fn answer_after_unpairing(server: &Peer, laptop: &Peer, info: aitvaras_peer::JoinInfo) {
    let (release, block) = hold_writer(laptop).await;
    let client = server.client(laptop);
    let late = tokio::spawn(async move { client.join(info).await });
    // Only lets code that reads before its write do so before the unpair;
    // what the laptop ends with doesn't depend on it.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let server_id = server.mesh.local_id();
    let (core, hex) = (laptop.core.clone(), server.id());
    let unpair = tokio::spawn(async move { core.unpair(&hex).await });
    eventually(async || !laptop.mesh.trust().is_waiting(&server_id)).await;
    release.send(()).unwrap();
    block.await.unwrap().unwrap();
    unpair.await.unwrap().unwrap();
    // Answered only after the laptop handled it.
    let _ = late.await;
}

/// "You're in", stored after the user unpaired the server on the waiting
/// laptop: it joins nothing and trusts nobody again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_stored_after_unpairing_joins_nothing() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    assert!(matches!(laptop.state().await, GroupState::Waiting { .. }));
    let entry = |p: &Peer, role| accepted::Accepted {
        mesh_id: p.id(),
        role: Some(role),
        name: p.name.into(),
        upgraded: false,
    };
    let info = aitvaras_peer::JoinInfo {
        role: DeviceRole::Server,
        name: "Server".into(),
        grouped: true,
        accepts: true,
        approvers: Vec::new(),
        records: Vec::new(),
        yours: Vec::new(),
        group: vec![
            entry(&server, DeviceRole::Server),
            entry(&mac, DeviceRole::Screen),
            entry(&laptop, DeviceRole::Screen),
        ],
    };
    answer_after_unpairing(&server, &laptop, info).await;
    assert_eq!(laptop.state().await, GroupState::Alone);
    assert!(
        !laptop.accepts(&server),
        "joined the group after the unpair"
    );
    assert!(
        !laptop.mesh.trust().is_pinned(&server.mesh.local_id()),
        "trusted again"
    );
}

/// "I have no group" (the laptop would introduce the server), stored
/// after the user unpaired it there: it introduces nobody, and the key
/// stays forgotten.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_stored_after_unpairing_introduces_nobody() {
    let net = MemoryNetwork::new();
    let (server, _mac) = two(&net).await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    assert!(matches!(laptop.state().await, GroupState::Waiting { .. }));
    let info = aitvaras_peer::JoinInfo {
        role: DeviceRole::Server,
        name: "Server".into(),
        grouped: false,
        accepts: false,
        approvers: Vec::new(),
        records: Vec::new(),
        yours: Vec::new(),
        group: Vec::new(),
    };
    answer_after_unpairing(&server, &laptop, info).await;
    let id = server.id();
    let forgotten = laptop
        .core
        .store()
        .read(move |conn| Ok(accepted::forgotten(conn)?.contains(&id)))
        .unwrap();
    assert!(forgotten, "the key isn't forgotten any more");
    assert!(
        !laptop.accepts(&server),
        "accepted the server after the unpair"
    );
    assert!(
        !laptop.mesh.trust().is_pinned(&server.mesh.local_id()),
        "trusted again"
    );
    assert_eq!(laptop.state().await, GroupState::Alone);
}

/// A pin held back: says when it waits, waits to be let go, says when it
/// is done.
struct Held {
    waits: tokio::sync::oneshot::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
    done: tokio::sync::oneshot::Sender<()>,
}

/// Watches one key's trust on a device: every pin and revoke of it, in
/// order, and it can hold the next pin of it until the test lets it go.
#[derive(Default)]
struct PinGate {
    /// Waiting and removed keys expected at the first handshake.
    check_at_listen: Option<(DeviceId, DeviceId)>,
    key: std::sync::Mutex<Option<DeviceId>>,
    events: std::sync::Mutex<Vec<&'static str>>,
    held: std::sync::Mutex<Option<Held>>,
    /// The mesh can't take a new key.
    refuses_keys: std::sync::atomic::AtomicBool,
    /// No request of this device gets an answer.
    fails_requests: std::sync::atomic::AtomicBool,
    /// Where the core told it to answer.
    reach: std::sync::Mutex<Vec<std::net::IpAddr>>,
}

impl PinGate {
    fn watch(&self, key: DeviceId) {
        *self.key.lock().unwrap() = Some(key);
    }

    /// The next pin of the key waits until the returned sender sends.
    /// The receivers say when one waits, and when it is done.
    fn hold_next_pin(
        &self,
    ) -> (
        std::sync::mpsc::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Receiver<()>,
    ) {
        let (let_go, release) = std::sync::mpsc::channel();
        let (waits, waiting) = tokio::sync::oneshot::channel();
        let (done, finished) = tokio::sync::oneshot::channel();
        *self.held.lock().unwrap() = Some(Held {
            waits,
            release,
            done,
        });
        (let_go, waiting, finished)
    }

    fn watches(&self, id: &DeviceId) -> bool {
        *self.key.lock().unwrap() == Some(*id)
    }

    fn saw(&self, id: &DeviceId, what: &'static str) {
        if self.watches(id) {
            self.events.lock().unwrap().push(what);
        }
    }

    fn events(&self) -> Vec<&'static str> {
        self.events.lock().unwrap().clone()
    }
}

#[derive(Clone)]
struct Gated {
    inner: MemoryMesh,
    gate: Arc<PinGate>,
}

impl std::fmt::Debug for Gated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Gated")
    }
}

#[async_trait::async_trait]
impl Mesh for Gated {
    fn local_id(&self) -> DeviceId {
        self.inner.local_id()
    }
    async fn request_with_check(
        &self,
        to: DeviceId,
        body: Vec<u8>,
        deadline: Duration,
    ) -> Result<(Vec<u8>, aitvaras_mesh::VersionCheck), aitvaras_mesh::MeshError> {
        if self.gate.fails_requests.load(Ordering::SeqCst) {
            return Err(aitvaras_mesh::MeshError::Timeout);
        }
        self.inner.request_with_check(to, body, deadline).await
    }
    async fn send(
        &self,
        to: DeviceId,
        body: Vec<u8>,
        deadline: Duration,
    ) -> Result<(), aitvaras_mesh::MeshError> {
        self.inner.send(to, body, deadline).await
    }
    fn is_checked(&self, to: &DeviceId) -> bool {
        self.inner.is_checked(to)
    }
    fn sign(&self, message: &[u8]) -> Option<aitvaras_mesh::Signature> {
        self.inner.sign(message)
    }
}

#[async_trait::async_trait]
impl Network for Gated {
    fn listens_on_demand(&self) -> bool {
        self.gate.check_at_listen.is_some()
    }
    fn set_listening(&self, listen: bool) -> Result<(), aitvaras_mesh::MeshError> {
        let (waiting, removed) = self.gate.check_at_listen.unwrap();
        assert!(listen);
        assert!(self.inner.trust().is_waiting(&waiting));
        assert!(self.inner.trust().is_removed(&removed));
        self.gate.events.lock().unwrap().push("listen");
        Ok(())
    }

    async fn pair(
        &self,
        link: &aitvaras_mesh::PairingLink,
    ) -> Result<(), aitvaras_mesh::MeshError> {
        Network::pair(&self.inner, link).await
    }
    fn revoke(&self, id: &DeviceId) {
        self.gate.saw(id, "revoke");
        Network::revoke(&self.inner, id);
    }
    fn remove(&self, id: &DeviceId) {
        self.gate.saw(id, "revoke");
        Network::remove(&self.inner, id);
    }
    fn dismiss(&self, id: &DeviceId, by: &str) {
        self.gate.saw(id, "revoke");
        Network::dismiss(&self.inner, id, by);
    }
    fn farewells(&self) -> Option<tokio::sync::watch::Receiver<aitvaras_mesh::Farewell>> {
        Network::farewells(&self.inner)
    }
    fn replace_identity(&self, identity: DeviceIdentity) -> Result<(), aitvaras_mesh::MeshError> {
        if self.gate.refuses_keys.load(Ordering::SeqCst) {
            return Err(aitvaras_mesh::MeshError::Setup("no new key".into()));
        }
        Network::replace_identity(&self.inner, identity)
    }
    fn set_reach(&self, only: Vec<std::net::IpAddr>) {
        *self.gate.reach.lock().unwrap() = only;
    }
    fn hold_pairings(&self) {
        Network::hold_pairings(&self.inner);
    }
    fn wait(&self, id: DeviceId) {
        Network::wait(&self.inner, id);
    }
    fn waiting(&self) -> Vec<DeviceId> {
        Network::waiting(&self.inner)
    }
    fn pin(&self, id: DeviceId) {
        let held = if self.gate.watches(&id) {
            self.gate.held.lock().unwrap().take()
        } else {
            None
        };
        let done = held.map(|held| {
            let _ = held.waits.send(());
            let _ = held.release.recv();
            held.done
        });
        // Recorded as it happens, after any hold.
        self.gate.saw(&id, "pin");
        Network::pin(&self.inner, id);
        if let Some(done) = done {
            let _ = done.send(());
        }
    }
    fn pinned(&self) -> Vec<DeviceId> {
        Network::pinned(&self.inner)
    }
    fn open_pairing(&self) -> Result<aitvaras_mesh::PairingLink, aitvaras_mesh::MeshError> {
        Network::open_pairing(&self.inner)
    }
    fn close_pairing(&self) {
        Network::close_pairing(&self.inner);
    }
    fn pairing_window(&self) -> tokio::sync::watch::Receiver<Option<tokio::time::Instant>> {
        Network::pairing_window(&self.inner)
    }
    fn set_addrs(&self, id: DeviceId, addrs: Vec<std::net::SocketAddr>) {
        Network::set_addrs(&self.inner, id, addrs);
    }
}

/// A device told it was removed forgets a key the user removes there
/// while the step that brings its trusted keys in line has read the list
/// with that key in it: the key is never pinned again after it was
/// dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_forgotten_while_the_keys_are_brought_in_line_stays_forgotten() {
    let net = MemoryNetwork::new();
    let server = peer(&net, "Server").await;
    let gate = Arc::new(PinGate::default());
    let mac = start_with(
        &net,
        "Mac",
        Arc::default(),
        Arc::new(tempfile::tempdir().unwrap()),
        Some(gate.clone()),
    )
    .await;
    mac.core.pair(&server.link()).await.unwrap();
    joined(&server.core).await;
    let phone = peer(&net, "Phone").await;
    phone.core.pair(&server.link()).await.unwrap();
    let_in(&mac.core, &phone.core).await;
    eventually(async || {
        mac.catch_up().await;
        mac.accepts(&phone)
    })
    .await;
    phone.core.unpair(&mac.id()).await.unwrap();
    eventually(async || matches!(mac.state().await, GroupState::Removed { .. })).await;

    let phone_id = phone.mesh.local_id();
    gate.watch(phone_id);
    let (release, waiting, finished) = gate.hold_next_pin();
    // Any change to the devices brings the trusted keys in line again.
    mac.core
        .store()
        .write(|ctx| ctx.set_joining(None))
        .await
        .unwrap();
    waiting.await.unwrap();
    let (core, hex) = (mac.core.clone(), phone.id());
    let mut unpair = tokio::spawn(async move { core.unpair(&hex).await });
    // Only gives an unpair that doesn't wait for that step the time to
    // finish first; what the Mac ends with doesn't depend on it.
    let early = tokio::time::timeout(Duration::from_millis(200), &mut unpair)
        .await
        .ok();
    release.send(()).unwrap();
    match early {
        Some(done) => done,
        None => unpair.await,
    }
    .unwrap()
    .unwrap();
    finished.await.unwrap();
    let events = gate.events();
    let dropped = events
        .iter()
        .position(|e| *e == "revoke")
        .expect("never dropped");
    assert!(
        !events[dropped..].contains(&"pin"),
        "trusted again after it was dropped: {events:?}"
    );
    assert!(!mac.mesh.trust().is_pinned(&phone_id), "still trusted");
    let file = Peers::load(&mac.dir.path().join("peers.json"));
    assert!(!file.pinned.contains(&phone.id()), "saved as trusted");
}

/// The mesh can't take the new key after the database did (#333): this
/// device trusts nobody any more, and where it answers still follows the
/// settings. The next try goes on with the same key.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mesh_that_cant_take_the_new_key_trusts_nobody() {
    let net = MemoryNetwork::new();
    let server = peer(&net, "Server").await;
    let gate = Arc::new(PinGate::default());
    let dir = Arc::new(tempfile::tempdir().unwrap());
    let mac = start_with(&net, "Mac", Arc::default(), dir, Some(gate.clone())).await;
    mac.core.pair(&server.link()).await.unwrap();
    joined(&server.core).await;
    let old = mac.id();
    gate.refuses_keys.store(true, Ordering::SeqCst);
    mac.core.prepare_pairing(true).await.unwrap_err();
    let new = mac.core.store().read(devices::key_in_use).unwrap().unwrap();
    assert_eq!(mac.mesh.trust().pinned(), []);
    let file = Peers::load(&mac.dir.path().join("peers.json"));
    assert_eq!(file, Peers::default());

    let only: std::net::IpAddr = [192, 0, 2, 7].into();
    let setting = aitvaras_model::settings::id::NETWORK_ADDRESSES;
    mac.core
        .store()
        .write(move |ctx| ctx.set_setting(setting, None, serde_json::json!([only.to_string()])))
        .await
        .unwrap();
    eventually(async || *gate.reach.lock().unwrap() == [only]).await;
    assert_eq!((mac.id(), mac.mesh.trust().pinned()), (old, vec![]));

    gate.refuses_keys.store(false, Ordering::SeqCst);
    assert!(mac.core.prepare_pairing(false).await.unwrap());
    assert_eq!(mac.id(), new);
}

/// The key store holds another key than the one in use (the earlier one was
/// lost while the app ran): the next pairing starts over with it. It trusts
/// nobody from before, and waits for the OK like any new device.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_lost_while_running_starts_over_at_the_next_pairing() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    let old = mac.id();
    let found = DeviceIdentity::generate().unwrap();
    found.save(mac.keys.as_ref()).unwrap();
    mac.core.pair(&server.link()).await.unwrap();
    assert_ne!(mac.id(), old);
    assert_eq!(mac.id(), found.id().to_hex());
    assert!(matches!(mac.state().await, GroupState::Waiting { .. }));
    assert_eq!(mac.mesh.trust().pinned(), []);
    // The rounds go on, so it hears of the OK. The old key is still a
    // device with a screen, which has to give it.
    server.core.unpair(&old).await.unwrap();
    eventually(async || matches!(mac.state().await, GroupState::Member)).await;
    let server_id = server.mesh.local_id();
    eventually(async || mac.mesh.trust().is_pinned(&server_id)).await;
}

/// This device dropped the key itself (#339): that its own mesh then refuses
/// to ask isn't the other device turning this one down, also when the key is
/// trusted again before the answer counts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_dropped_here_doesnt_count_as_turned_down() {
    let net = MemoryNetwork::new();
    let (server, _mac) = two(&net).await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    let waits = laptop.state().await;
    assert!(matches!(waits, GroupState::Waiting { .. }));
    let server_id = server.mesh.local_id();
    for n in 0..50u32 {
        laptop.mesh.trust().revoke(&server_id);
        // Any change to the devices makes it ask again.
        let other = format!("{n:064x}");
        let store = laptop.core.store();
        store
            .write(move |ctx| ctx.set_to_tell(&other, true))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(u64::from(n % 10))).await;
        laptop.mesh.trust().wait(server_id);
        assert_eq!(laptop.state().await, waits, "after {n}");
    }
    // It still hears of a real one.
    server.core.unpair(&laptop.id()).await.unwrap();
    eventually(async || matches!(laptop.state().await, GroupState::Removed { .. })).await;
}

/// Another connection has the device's database, so none of its writes can
/// start. A round with the other devices would hold the test up for each of
/// its own writes, so none runs then, nor while the second value lives.
async fn lock_database(peer: &Peer) -> (rusqlite::Connection, impl Drop + '_) {
    tokio::time::sleep(Duration::from_millis(300)).await;
    let quiet = peer.core.pairing_settled().await;
    let other = rusqlite::Connection::open(peer.dir.path().join("core.sqlite")).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    (other, quiet)
}

/// The app drops Stop Waiting on the way, as when it is closed (#339). What
/// was asked for still happens as a whole, or not at all when it can't be
/// stored: never a key that is gone while the device goes on waiting.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropped_stop_waiting_leaves_nothing_half_done() {
    for fails in [false, true] {
        let net = MemoryNetwork::new();
        let (server, _mac) = two(&net).await;
        let laptop = peer(&net, "Laptop").await;
        laptop.core.pair(&server.link()).await.unwrap();
        let waits = laptop.state().await;
        assert!(matches!(waits, GroupState::Waiting { .. }));
        let server_id = server.mesh.local_id();
        let (other, quiet) = lock_database(&laptop).await;
        let core = laptop.core.clone();
        let stop = tokio::spawn(async move { core.stop_waiting().await });
        drop(quiet);
        // In between: the key is gone, and that isn't stored.
        eventually(async || !laptop.mesh.trust().is_waiting(&server_id)).await;
        stop.abort();
        assert!(stop.await.unwrap_err().is_cancelled());
        if !fails {
            drop(other);
            eventually(async || laptop.state().await == GroupState::Alone).await;
            assert!(!laptop.mesh.trust().is_waiting(&server_id));
            let forgotten = laptop.core.store().read(accepted::forgotten).unwrap();
            assert!(forgotten.contains(&server.id()));
            continue;
        }
        // Writes go one after another: once this one failed, so has that.
        let next = laptop.core.store().write(|_| Ok(())).await;
        assert!(next.is_err());
        drop(other);
        eventually(async || laptop.mesh.trust().is_waiting(&server_id)).await;
        assert_eq!(laptop.state().await, waits);
        laptop.core.stop_waiting().await.unwrap();
        assert_eq!(laptop.state().await, GroupState::Alone);
    }
}

/// A pairing that fails drops the other device's key. This device waited
/// for that one since an earlier pairing: it doesn't any more, and it isn't
/// shown as removed (#339).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_pairing_ends_the_waiting_from_an_earlier_one() {
    let net = MemoryNetwork::new();
    let server = peer(&net, "Server").await;
    let mac = peer(&net, "Mac").await;
    mac.core.pair(&server.link()).await.unwrap();
    joined(&server.core).await;
    let gate = Arc::new(PinGate::default());
    let dir = Arc::new(tempfile::tempdir().unwrap());
    let laptop = start_with(&net, "Laptop", Arc::default(), dir, Some(gate.clone())).await;
    laptop.core.pair(&server.link()).await.unwrap();
    assert!(matches!(laptop.state().await, GroupState::Waiting { .. }));
    // The key pairs, and what the two tell each other then fails.
    gate.fails_requests.store(true, Ordering::SeqCst);
    laptop.core.pair(&server.link()).await.unwrap_err();
    assert_eq!(laptop.state().await, GroupState::Alone);
    assert!(!laptop.mesh.trust().is_waiting(&server.mesh.local_id()));
    gate.fails_requests.store(false, Ordering::SeqCst);
    for _ in 0..25 {
        assert_eq!(laptop.state().await, GroupState::Alone);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The same link again works.
    laptop.core.pair(&server.link()).await.unwrap();
    let_in(&mac.core, &laptop.core).await;
}

/// The same, and the database is locked: the earlier waiting can't be ended,
/// so it goes on with its key, and an OK still lets this device in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_pairing_that_cant_be_stored_goes_on_waiting() {
    let net = MemoryNetwork::new();
    let server = peer(&net, "Server").await;
    let mac = peer(&net, "Mac").await;
    mac.core.pair(&server.link()).await.unwrap();
    joined(&server.core).await;
    let gate = Arc::new(PinGate::default());
    let dir = Arc::new(tempfile::tempdir().unwrap());
    let laptop = start_with(&net, "Laptop", Arc::default(), dir, Some(gate.clone())).await;
    laptop.core.pair(&server.link()).await.unwrap();
    let waits = laptop.state().await;
    assert!(matches!(waits, GroupState::Waiting { .. }));
    gate.fails_requests.store(true, Ordering::SeqCst);
    let link = server.link();
    let (other, quiet) = lock_database(&laptop).await;
    drop(quiet);
    laptop.core.pair(&link).await.unwrap_err();
    drop(other);
    assert_eq!(laptop.state().await, waits);
    assert!(laptop.mesh.trust().is_waiting(&server.mesh.local_id()));
    gate.fails_requests.store(false, Ordering::SeqCst);
    let_in(&mac.core, &laptop.core).await;
}

/// A first pairing that fails leaves no key behind, also when the database
/// is locked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_first_pairing_that_cant_be_stored_waits_for_nobody() {
    let net = MemoryNetwork::new();
    let server = peer(&net, "Server").await;
    let gate = Arc::new(PinGate::default());
    let dir = Arc::new(tempfile::tempdir().unwrap());
    let laptop = start_with(&net, "Laptop", Arc::default(), dir, Some(gate.clone())).await;
    gate.fails_requests.store(true, Ordering::SeqCst);
    let link = server.link();
    let (_lock, quiet) = lock_database(&laptop).await;
    drop(quiet);
    laptop.core.pair(&link).await.unwrap_err();
    assert!(!laptop.mesh.trust().is_waiting(&server.mesh.local_id()));
}

/// Two devices removed at once while the database is locked: both are out
/// and know who removed them before anything is stored, and both removals
/// are stored once the database is free.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_removals_at_once_dont_wait_for_each_other() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    let removed = [&server, &phone];
    let (lock, quiet) = lock_database(&mac).await;
    drop(quiet);
    let started = tokio::time::Instant::now();
    let unpairs = removed.map(|peer| {
        let (core, id) = (mac.core.clone(), peer.id());
        tokio::spawn(async move { core.unpair(&id).await })
    });
    for peer in removed {
        let farewell = peer.mesh.farewells();
        eventually(async || {
            !mac.mesh.trust().is_pinned(&peer.mesh.local_id())
                && farewell.borrow().as_ref().is_some_and(|f| f.by == "Mac")
        })
        .await;
    }
    // The database keeps a write waiting for five seconds.
    let cut_off = started.elapsed();
    assert!(cut_off < Duration::from_secs(3), "out after {cut_off:?}");
    drop(lock);
    for unpair in unpairs {
        unpair.await.unwrap().unwrap();
    }
    for peer in removed {
        let id = peer.id();
        let standing = mac
            .core
            .store()
            .read(move |conn| aitvaras_store::devices::standing(conn, &id))
            .unwrap();
        assert_eq!(standing, aitvaras_store::devices::Standing::Removed);
    }
}

/// An answer that is stored while the server's key is gone for a moment
/// (an unpair that then can't be stored) doesn't end the waiting.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_without_its_key_doesnt_end_the_waiting() {
    let net = MemoryNetwork::new();
    let (server, _mac) = two(&net).await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    let waits = laptop.state().await;
    assert!(matches!(waits, GroupState::Waiting { .. }));
    let server_id = server.mesh.local_id();
    let info = aitvaras_peer::JoinInfo {
        role: DeviceRole::Server,
        name: "Server".into(),
        grouped: true,
        accepts: false,
        approvers: vec!["Mac".into()],
        records: Vec::new(),
        yours: Vec::new(),
        group: Vec::new(),
    };
    let (release, block) = hold_writer(&laptop).await;
    let client = server.client(&laptop);
    let late = tokio::spawn(async move { client.join(info).await });
    // The answer is behind the held write by then.
    tokio::time::sleep(Duration::from_millis(300)).await;
    laptop.mesh.trust().revoke(&server_id);
    release.send(()).unwrap();
    block.await.unwrap().unwrap();
    // And this one behind the answer.
    laptop.core.store().write(|_| Ok(())).await.unwrap();
    laptop.mesh.trust().wait(server_id);
    assert_eq!(laptop.state().await, waits);
    let _ = late.await;
}

/// Unpairing while this device is being let in, or removed (#339): what
/// counts is how it stands when the removal is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unpair_goes_by_how_the_device_stands_when_it_is_stored() {
    for let_in in [true, false] {
        let net = MemoryNetwork::new();
        let (server, mac) = two(&net).await;
        if let_in {
            let me = mac.core.store();
            me.write(|ctx| ctx.set_removed_by(Some("Server")))
                .await
                .unwrap();
        }
        // The change is ahead of the unpair in the queue of writes.
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (started, running) = tokio::sync::oneshot::channel::<()>();
        let store = mac.core.store().clone();
        let change = tokio::spawn(async move {
            store
                .write(move |ctx| {
                    let _ = started.send(());
                    let _ = held.recv();
                    ctx.set_removed_by((!let_in).then_some("Server"))
                })
                .await
        });
        running.await.unwrap();
        let (core, id) = (mac.core.clone(), server.id());
        let unpair = tokio::spawn(async move { core.unpair(&id).await });
        // Only gives one that reads first the time to do so.
        tokio::time::sleep(Duration::from_millis(300)).await;
        release.send(()).unwrap();
        change.await.unwrap().unwrap();
        let unpaired = unpair.await.unwrap();
        // Never a removal for every device: one that was removed can't make
        // it, and one that didn't belong yet wasn't asked for it.
        assert_ne!(mac.standing(&server), Standing::Removed);
        let server_id = server.mesh.local_id();
        assert!(!mac.mesh.trust().is_removed(&server_id));
        if let_in {
            // The user hears that the server is still paired, and it is.
            let error = unpaired.unwrap_err().to_string();
            assert!(error.contains("still paired"), "{error}");
            eventually(async || mac.mesh.trust().is_pinned(&server_id)).await;
            mac.core.unpair(&server.id()).await.unwrap();
            assert_eq!(mac.standing(&server), Standing::Removed);
        } else {
            unpaired.unwrap();
            let forgotten = mac.core.store().read(accepted::forgotten).unwrap();
            assert!(forgotten.contains(&server.id()));
            assert!(!mac.mesh.trust().is_pinned(&server_id));
        }
    }
}

/// The database is locked while the user unpairs or stops waiting (#339).
/// A device that belongs trusts the other one no longer all the same; one
/// that waits goes on as before, and says that it didn't work.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unpair_that_cant_be_stored_leaves_no_state_in_between() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    let laptop = peer(&net, "Laptop").await;
    laptop.core.pair(&server.link()).await.unwrap();
    let waits = laptop.state().await;
    assert!(matches!(waits, GroupState::Waiting { .. }));
    let server_id = server.mesh.local_id();
    let (mac_lock, mac_quiet) = lock_database(&mac).await;
    let (laptop_lock, laptop_quiet) = lock_database(&laptop).await;
    drop((mac_quiet, laptop_quiet));
    let id = server.id();
    let started = tokio::time::Instant::now();
    let cut_off = async {
        eventually(async || !mac.mesh.trust().is_pinned(&server_id)).await;
        started.elapsed()
    };
    let (member, waiting, cut_off) =
        tokio::join!(mac.core.unpair(&id), laptop.core.stop_waiting(), cut_off);
    assert!(member.is_err() && waiting.is_err());
    // The database keeps the write waiting for five seconds.
    assert!(cut_off < Duration::from_secs(3), "out after {cut_off:?}");
    drop((mac_lock, laptop_lock));
    assert!(mac.mesh.trust().is_removed(&server_id));
    assert_eq!(laptop.state().await, waits);
    assert!(laptop.mesh.trust().is_waiting(&server_id));
    // It works once the database does.
    laptop.core.stop_waiting().await.unwrap();
    assert_eq!(laptop.state().await, GroupState::Alone);
    assert!(!laptop.mesh.trust().is_waiting(&server_id));
}

/// A device that already belongs and waits on one of the group's devices
/// (one whose list was behind answered that it doesn't accept it yet, and
/// is away since): Stop Waiting records no removal and tells nobody, and
/// it stays in the group, trusting that device again like every other one
/// of the group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_waiting_on_a_device_that_belongs_keeps_it_in() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    // What an answer from the Mac leaves when its list is behind
    // (`absorb`). It's away now, so no newer answer ends the waiting.
    let mac_id = mac.mesh.local_id();
    net.set_online(mac_id, false);
    let waits = format!(r#"{{"device":"{}","on":[]}}"#, mac.id());
    phone
        .core
        .store()
        .write(move |ctx| ctx.set_joining(Some(&waits)))
        .await
        .unwrap();
    assert!(matches!(phone.state().await, GroupState::Waiting { .. }));
    let before = removals(&phone);
    phone.core.stop_waiting().await.unwrap();
    assert_eq!(phone.state().await, GroupState::Member);
    assert_eq!(removals(&phone), before, "a removal in the log");
    // It forgets the device it waited on only, not the rest of its group.
    let forgotten = phone.core.store().read(accepted::forgotten).unwrap();
    assert!(forgotten.is_empty(), "forgot one: {forgotten:?}");
    assert!(
        phone.mesh.trust().is_pinned(&mac_id),
        "dropped the key of a device it belongs with"
    );
    net.set_online(mac_id, true);
    for device in [&server, &mac] {
        device.catch_up().await;
        assert!(device.accepts(&phone), "{} was told", device.name);
    }
    phone.catch_up().await;
    assert!(phone.accepts(&server) && phone.accepts(&mac));
    assert_eq!(phone.state().await, GroupState::Member);
    // Nothing waits any more: a second time is refused.
    assert!(phone.core.stop_waiting().await.is_err());
}

// "May use this device" (D35): being let in gives sync and chat copies;
// using a device takes that device's own yes.

const NOT_ALLOWED: &str = "notAllowed";

/// What `from` gets for `message` from `to`: the kind of the error, if any.
async fn answer(from: &Peer, to: &Peer, message: serde_json::Value) -> Result<(), String> {
    match from.client(to).app(message).await {
        Ok(reply) => match reply.pointer("/error/kind") {
            Some(kind) => Err(kind.as_str().unwrap_or_default().to_owned()),
            None => Ok(()),
        },
        Err(error) => Err(error.to_string()),
    }
}

async fn may(user: &Peer, used: &Peer) -> bool {
    let id = user.id();
    used.core
        .store()
        .read(|conn| aitvaras_store::access::may_use(conn, &id))
        .unwrap()
}

/// Every message of the wire format's own examples, and those that run
/// something without being an action.
fn requests() -> Vec<serde_json::Value> {
    let known = include_str!("snapshots/wire_format__remote_messages.snap");
    let json = known.splitn(3, "---").nth(2).unwrap();
    let mut all: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
    let id = uuid::Uuid::new_v4();
    let general = aitvaras_model::ProjectId::GENERAL;
    for screen in ["projects", "chats", "approvals", "settings"] {
        all.push(serde_json::json!({"type": "subscribe", "sub": 9, "screen": {"type": screen}}));
    }
    for action in [
        serde_json::json!({"type": "approve", "card": id, "forProject": false}),
        serde_json::json!({"type": "sendMessage", "chat": id, "text": "Hi"}),
        serde_json::json!({"type": "createProjectFolder", "project": id}),
        serde_json::json!({"type": "cancelLogin", "login": id}),
    ] {
        all.push(serde_json::json!({"type": "action", "action": action}));
    }
    all.push(serde_json::json!({"type": "workerOptions", "project": general}));
    all.push(serde_json::json!({"type": "projectPresence", "project": general}));
    all.push(serde_json::json!({"type": "chatAddress", "project": general, "chat": id}));
    all
}

/// The attack a paired but hacked device would try: everything, one by one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_wasnt_allowed_can_run_nothing() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    assert!(!may(&mac, &server).await && !may(&server, &mac).await);
    let passes = [
        "unsubscribe",
        "keep",
        "batch",
        "ended",
        "opsChanged",
        "mirrorHeads",
        "mirrorRows",
        "mirrorsChanged",
        "mirrorOwnerOnline",
        // Answered with a no, whatever the user does (D41).
        "userThere",
    ];
    server.core.user_is_here();
    let mut refused = 0;
    for message in requests() {
        let kind = message["type"].as_str().unwrap().to_owned();
        let own_page = message.pointer("/screen/type") == Some(&"device".into());
        let switch = ["setAccess", "askAccess"]
            .iter()
            .any(|&action| message.pointer("/action/type") == Some(&action.into()));
        let got = answer(&mac, &server, message.clone()).await;
        if passes.contains(&kind.as_str()) || own_page || switch {
            assert_ne!(got, Err(NOT_ALLOWED.into()), "{message}");
        } else {
            assert_eq!(got, Err(NOT_ALLOWED.into()), "{message}");
            refused += 1;
        }
    }
    assert!(refused > 25, "only {refused} were tried");
    // The two requests outside the app's messages.
    let client = mac.client(&server);
    assert!(client.start_update().await.is_err());
    let card = uuid::Uuid::new_v4();
    let error = client.decide(card, true).await.unwrap_err().to_string();
    assert!(error.contains("isn't allowed"), "{error}");
    // Sync and status go on, and say so.
    assert_eq!(client.status().await.unwrap().may_use, Some(false));
    client.sync(mac.core.store()).await.unwrap();

    // With the yes, the same requests are answered.
    server
        .core
        .set_device_access(&mac.id(), true, None)
        .await
        .unwrap();
    for message in requests() {
        let got = answer(&mac, &server, message.clone()).await;
        assert_ne!(got, Err(NOT_ALLOWED.into()), "{message}");
    }
    assert_eq!(client.status().await.unwrap().may_use, Some(true));
    // That was one direction only.
    assert!(!may(&server, &mac).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_only_screen_can_allow_itself() {
    let net = MemoryNetwork::new();
    let (server, mac) = two(&net).await;
    let on = |who: &Peer, used: &Peer| who.core.on(&used.id()).unwrap();
    // The server has no screen, so it can't, for itself or others.
    let set = serde_json::json!({"type": "action", "action": {
        "type": "setAccess", "device": server.id(), "allowed": true,
    }});
    assert!(answer(&server, &mac, set).await.is_err());
    assert!(!may(&server, &mac).await);

    on(&mac, &server).set_access(&mac.id(), true).await.unwrap();
    assert!(may(&mac, &server).await);

    // A phone joins. It is let in, but may not use the server, and can't
    // allow itself now that the Mac could say no.
    let phone = peer(&net, "Phone").await;
    phone.core.pair(&server.link()).await.unwrap();
    let_in(&mac.core, &phone.core).await;
    eventually(async || {
        server.catch_up().await;
        server.accepts(&phone)
    })
    .await;
    let refused = on(&phone, &server).set_access(&phone.id(), true).await;
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("on another one with a screen")
    );
    assert!(!may(&phone, &server).await);
    on(&mac, &server)
        .set_access(&phone.id(), true)
        .await
        .unwrap();
    assert!(may(&phone, &server).await);

    // Off is immediate, and in the server's log with who asked.
    on(&mac, &server)
        .set_access(&phone.id(), false)
        .await
        .unwrap();
    let chats = serde_json::json!({"type": "subscribe", "sub": 1, "screen": {"type": "chats"}});
    assert_eq!(
        answer(&phone, &server, chats).await,
        Err(NOT_ALLOWED.into())
    );
    let log = server
        .core
        .store()
        .read(|conn| aitvaras_store::activity::range(conn, 1, 100))
        .unwrap();
    let changes = log
        .iter()
        .filter(|e| e.tool == aitvaras_viewmodels::ACCESS_TOOL)
        .count();
    assert_eq!(changes, 4, "the refused one too");
    for made_up in ["", "nobody", &"ab".repeat(32), &server.id()] {
        assert!(on(&mac, &server).set_access(made_up, true).await.is_err());
    }
}

/// A removed device's yes goes with it: neither its old key nor the new
/// one it comes back with may use anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_device_comes_back_without_its_access() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    server
        .core
        .set_device_access(&phone.id(), true, None)
        .await
        .unwrap();
    assert!(may(&phone, &server).await);
    let old = phone.id();
    mac.core.unpair(&old).await.unwrap();
    eventually(async || {
        server.catch_up().await;
        !server.accepts(&phone)
    })
    .await;
    let old_may = |id: String| {
        server
            .core
            .store()
            .read(move |conn| aitvaras_store::access::may_use(conn, &id))
            .unwrap()
    };
    assert!(!old_may(old.clone()));
    phone.core.pair(&server.link()).await.unwrap();
    assert_ne!(phone.id(), old, "a new key");
    let_in(&mac.core, &phone.core).await;
    eventually(async || {
        server.catch_up().await;
        server.accepts(&phone)
    })
    .await;
    assert!(!may(&phone, &server).await);
    assert!(!old_may(old));
}

/// The attack on "only while no other device has a screen": remove the
/// others first, which needs no OK, then ask again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_the_other_screens_doesnt_let_a_device_allow_itself() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    let ask = async || {
        phone
            .core
            .on(&server.id())
            .unwrap()
            .set_access(&phone.id(), true)
            .await
    };
    assert!(ask().await.is_err());
    phone.core.unpair(&mac.id()).await.unwrap();
    eventually(async || {
        server.catch_up().await;
        server.standing(&mac) == Standing::Removed
    })
    .await;
    assert!(ask().await.is_err());
    assert!(!may(&phone, &server).await);
    // The way out is at the device itself.
    server
        .core
        .set_device_access(&phone.id(), true, None)
        .await
        .unwrap();
    assert!(may(&phone, &server).await);
}

/// One step further: the last screen lets in a key of its own (D9), and
/// that one is "another device with a screen". Neither gets in, in either
/// order; a device that may use the server can still allow others.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_key_doesnt_let_a_device_in_either() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    let allow = async |by: &Peer, device: &Peer| {
        by.core
            .on(&server.id())
            .unwrap()
            .set_access(&device.id(), true)
            .await
    };
    phone.core.unpair(&mac.id()).await.unwrap();
    eventually(async || {
        server.catch_up().await;
        server.standing(&mac) == Standing::Removed
    })
    .await;
    let second = peer(&net, "Second").await;
    phone.core.pair(&second.link()).await.unwrap();
    joined(&second.core).await;
    eventually(async || {
        server.catch_up().await;
        server.accepts(&second)
    })
    .await;
    assert!(allow(&phone, &second).await.is_err());
    assert!(allow(&second, &phone).await.is_err());
    assert!(!may(&second, &server).await && !may(&phone, &server).await);

    server
        .core
        .set_device_access(&phone.id(), true, None)
        .await
        .unwrap();
    allow(&phone, &second).await.unwrap();
    assert!(may(&second, &server).await);
}

// Asking to use a device (#624). Asking gives nothing; the yes stays the
// switch, given by another device.

/// What `viewer` sees of `used`'s page, as its app does.
#[derive(Default)]
struct Page(std::sync::Mutex<Option<aitvaras_viewmodels::DeviceDetails>>);

impl aitvaras_viewmodels::DeviceListener for Page {
    fn on_patches(&self, patches: Vec<aitvaras_viewmodels::DevicePatch>) {
        for patch in patches {
            let aitvaras_viewmodels::DevicePatch::Reset { details } = patch;
            *self.0.lock().unwrap() = Some(details);
        }
    }
}

impl Page {
    fn row(&self, of: &Peer) -> Option<aitvaras_viewmodels::AccessRow> {
        let details = self.0.lock().unwrap();
        let rows = details.as_ref().map(|d| d.access.clone())?;
        rows.into_iter().find(|row| row.device == of.id())
    }

    fn ask(&self, of: &Peer) -> Option<AccessAsk> {
        self.row(of).and_then(|row| row.ask)
    }

    async fn shows(&self, of: &Peer, wanted: impl Fn(Option<AccessAsk>) -> bool) {
        eventually(async || self.row(of).is_some() && wanted(self.ask(of))).await;
    }

    async fn waits(&self, of: &Peer) -> u64 {
        self.shows(of, |ask| matches!(ask, Some(AccessAsk::Waits { .. })))
            .await;
        match self.ask(of) {
            Some(AccessAsk::Waits { asked_ms }) => asked_ms,
            other => panic!("{other:?}"),
        }
    }
}

fn watch(viewer: &Peer, used: &Peer) -> (Arc<Page>, aitvaras_viewmodels::Subscription) {
    let page = Arc::new(Page::default());
    let on = viewer.core.on(&used.id()).unwrap();
    (page.clone(), on.subscribe_device(page))
}

fn access_log(used: &Peer) -> usize {
    used.core
        .store()
        .read(|conn| aitvaras_store::activity::range(conn, 1, 500))
        .unwrap()
        .iter()
        .filter(|e| e.tool == aitvaras_viewmodels::ACCESS_TOOL)
        .count()
}

/// A server, a Mac that may use it, and a new user that may not.
async fn asking(net: &MemoryNetwork) -> (Peer, Peer, Peer) {
    let (server, user, new) = three(net).await;
    server
        .core
        .set_device_access(&user.id(), true, None)
        .await
        .unwrap();
    (server, user, new)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_request_and_one_yes_let_a_device_in() {
    let net = MemoryNetwork::new();
    let (server, user, new) = asking(&net).await;
    let (on_user, _a) = watch(&user, &server);
    let (on_new, _b) = watch(&new, &server);
    on_new
        .shows(&new, |ask| ask == Some(AccessAsk::CanAsk))
        .await;
    let row = on_new.row(&new).unwrap();
    assert_eq!(row.allow_on, ["Mac"], "the device named Mac here is `user`");
    assert!(!row.can_allow && !row.allow_there);

    let ask = new.core.on(&server.id()).unwrap();
    ask.ask_access().await.unwrap();
    let asked = on_user.waits(&new).await;
    on_new.waits(&new).await;
    assert!(!may(&new, &server).await, "asking gives nothing");
    let code = accepted::short_code(&new.id());
    assert_eq!(on_user.row(&new).unwrap().code, code);
    let notes = || {
        let mut all = user.notes.posted();
        all.retain(|n| n.id.starts_with("device-asks-"));
        all
    };
    eventually(async || notes().len() == 1).await;
    let note = notes().remove(0);
    assert_eq!(note.title, "\u{201c}Phone\u{201d} wants to use Server");
    assert!(note.body.contains(&code));
    assert_eq!(note.id, format!("device-asks-{}-{}", server.id(), new.id()));
    assert!(!new.said().iter().any(|t| t.contains("wants to use")));

    user.core
        .on(&server.id())
        .unwrap()
        .change_access(&new.id(), true, Some(asked))
        .await
        .unwrap();
    assert!(may(&new, &server).await);
    on_user.shows(&new, |ask| ask.is_none()).await;
    eventually(async || on_new.row(&new).is_some_and(|row| row.allowed)).await;
}

/// The attack: a device answers its own request, in every way there is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_cant_answer_its_own_request() {
    let net = MemoryNetwork::new();
    let (server, user, new) = asking(&net).await;
    let (on_user, _a) = watch(&user, &server);
    let on = new.core.on(&server.id()).unwrap();
    on.ask_access().await.unwrap();
    let asked = on_user.waits(&new).await;
    for time in [None, Some(asked), Some(0)] {
        assert!(on.change_access(&new.id(), true, time).await.is_err());
    }
    // Naming another device in the request changes nothing: it has no field
    // for one, and what is sent along is dropped.
    let posing = serde_json::json!({"type": "action", "action": {
        "type": "askAccess", "device": user.id(), "allowed": true,
    }});
    let _ = answer(&new, &server, posing).await;
    assert!(!may(&new, &server).await);
    // It can't take its request back and ask anew either, to be heard twice.
    on.set_access(&new.id(), false).await.unwrap();
    on.ask_access().await.unwrap();
    assert_eq!(on_user.waits(&new).await, asked);
}

/// Who may answer is the rule of the switch: not a server, and not a device
/// that may not use this one once a screen was removed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_device_that_may_allow_answers_a_request() {
    let net = MemoryNetwork::new();
    let (server, user, new) = asking(&net).await;
    let tablet = peer(&net, "Tablet").await;
    tablet.core.pair(&server.link()).await.unwrap();
    let_in(&user.core, &tablet.core).await;
    let gone = peer(&net, "Gone").await;
    gone.core.pair(&server.link()).await.unwrap();
    let_in(&user.core, &gone.core).await;
    user.core.unpair(&gone.id()).await.unwrap();
    eventually(async || {
        server.catch_up().await;
        server.accepts(&tablet) && server.standing(&gone) == Standing::Removed
    })
    .await;
    let (on_user, _a) = watch(&user, &server);
    let (on_tablet, _b) = watch(&tablet, &server);
    new.core
        .on(&server.id())
        .unwrap()
        .ask_access()
        .await
        .unwrap();
    let asked = on_user.waits(&new).await;
    // The tablet may not use the server: it isn't asked, hears nothing, and
    // its yes doesn't count.
    eventually(async || on_tablet.row(&new).is_some()).await;
    assert_eq!(on_tablet.ask(&new), None);
    let refused = tablet
        .core
        .on(&server.id())
        .unwrap()
        .change_access(&new.id(), true, Some(asked))
        .await;
    assert!(refused.is_err());
    assert!(!may(&new, &server).await);
    assert!(!tablet.said().iter().any(|t| t.contains("wants to use")));
    // A server asks for nothing.
    let ask = serde_json::json!({"type": "action", "action": {"type": "askAccess"}});
    assert!(answer(&server, &user, ask).await.is_err());
    assert_eq!(access_log(&user), 1, "refused, and in the log");
}

/// Many requests are one: one card, one notification, one line in the log.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_requests_from_one_device_are_one() {
    let net = MemoryNetwork::new();
    let (server, user, new) = asking(&net).await;
    let (on_user, _a) = watch(&user, &server);
    let on = new.core.on(&server.id()).unwrap();
    let before = access_log(&server);
    on.ask_access().await.unwrap();
    let asked = on_user.waits(&new).await;
    for _ in 0..20 {
        server.clock.advance_ms(1_000);
        on.ask_access().await.unwrap();
    }
    assert_eq!(access_log(&server), before + 1);

    // A no ends it, and holds for a day however often it asks.
    let answer = user.core.on(&server.id()).unwrap();
    answer
        .change_access(&new.id(), false, Some(asked))
        .await
        .unwrap();
    on_user.shows(&new, |ask| ask.is_none()).await;
    let logged = access_log(&server);
    for _ in 0..5 {
        let error = on.ask_access().await.unwrap_err().to_string();
        assert!(error.contains("tomorrow"), "{error}");
    }
    assert_eq!(access_log(&server), logged);
    let heard = |peer: &Peer| {
        let said = peer.said();
        said.iter().filter(|t| t.contains("wants to use")).count()
    };
    assert_eq!(heard(&user), 1);

    server
        .clock
        .advance_ms(aitvaras_store::access::ASK_LASTS_MS);
    on.ask_access().await.unwrap();
    eventually(async || on_user.waits(&new).await > asked).await;
    eventually(async || heard(&user) == 2).await;
    // The switch works all the time.
    answer.set_access(&new.id(), true).await.unwrap();
    assert!(may(&new, &server).await);
}

/// A late yes: to a request that ended, was answered elsewhere, or was
/// replaced by a newer one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_to_an_old_request_counts_for_nothing() {
    let net = MemoryNetwork::new();
    let (server, user, new) = asking(&net).await;
    let (on_user, _a) = watch(&user, &server);
    let on = new.core.on(&server.id()).unwrap();
    let yes = async |asked: u64| {
        user.core
            .on(&server.id())
            .unwrap()
            .change_access(&new.id(), true, Some(asked))
            .await
    };
    on.ask_access().await.unwrap();
    let first = on_user.waits(&new).await;
    server
        .clock
        .advance_ms(aitvaras_store::access::ASK_LASTS_MS);
    let error = yes(first).await.unwrap_err().to_string();
    assert!(error.contains("no longer waits"), "{error}");

    on.ask_access().await.unwrap();
    eventually(async || on_user.waits(&new).await != first).await;
    let second = on_user.waits(&new).await;
    assert!(yes(first).await.is_err(), "the older one");
    // Turned down at the server meanwhile.
    server
        .core
        .set_device_access(&new.id(), false, None)
        .await
        .unwrap();
    assert!(yes(second).await.is_err());
    assert!(!may(&new, &server).await);
}

/// The phone in a pocket: a request reaches it while it rests, and so does
/// its end, also when that came while the phone had no connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_reaches_a_resting_phone() {
    let net = MemoryNetwork::new();
    let (server, user, new) = asking(&net).await;
    let (on_user, _a) = watch(&user, &server);
    eventually(async || on_user.row(&new).is_some()).await;
    user.core.set_resting(true);
    let id = DeviceId::from_hex(&user.id()).unwrap();
    let rests = || server.mesh.resting().borrow().contains(&id);
    eventually(async || rests()).await;
    let on = new.core.on(&server.id()).unwrap();
    on.ask_access().await.unwrap();
    user.says("\u{201c}Phone\u{201d} wants to use Server").await;
    let asked = on_user.waits(&new).await;
    assert!(rests(), "still in the pocket");
    net.set_online(user.mesh.local_id(), false);
    // Answered elsewhere: the phone takes its notification back.
    server
        .core
        .change_access(&new.id(), false, Some(asked), None)
        .await
        .unwrap();
    // Until the phone's screen there was dropped, so that it starts over.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(on_user.ask(&new).is_some());
    net.set_online(user.mesh.local_id(), true);
    eventually(async || {
        user.core.look_for_devices().await;
        on_user.row(&new).is_some_and(|row| row.ask.is_none())
    })
    .await;
    assert!(rests());
}

/// A no is on the page of the device that asked at once, and so is the end
/// of a permission.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_device_that_asked_sees_the_answer_at_once() {
    let net = MemoryNetwork::new();
    let (server, user, new) = asking(&net).await;
    let (on_user, _a) = watch(&user, &server);
    let (on_new, _b) = watch(&new, &server);
    new.core
        .on(&server.id())
        .unwrap()
        .ask_access()
        .await
        .unwrap();
    let asked = on_user.waits(&new).await;
    on_new.waits(&new).await;
    let answer = user.core.on(&server.id()).unwrap();
    // Well below the 15 s after which a dropped screen starts over.
    let soon = Duration::from_secs(5);
    answer
        .change_access(&new.id(), false, Some(asked))
        .await
        .unwrap();
    let no = on_new.shows(&new, |ask| ask == Some(AccessAsk::TurnedDown));
    tokio::time::timeout(soon, no).await.unwrap();
    for allowed in [true, false] {
        answer.set_access(&new.id(), allowed).await.unwrap();
        let shown = eventually(async || on_new.row(&new).is_some_and(|r| r.allowed == allowed));
        tokio::time::timeout(soon, shown).await.unwrap();
    }
}

/// Nobody answered for a day: the card on the Mac that was asked goes away
/// by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_nobody_answered_leaves_the_mac() {
    let net = MemoryNetwork::new();
    let (_server, mac, phone) = three(&net).await;
    let on_mac = Arc::new(Groups::default());
    let _group = mac.core.subscribe_group(on_mac.clone());
    phone
        .core
        .on(&mac.id())
        .unwrap()
        .ask_access()
        .await
        .unwrap();
    let asks = || on_mac.last().map(|group| group.asks.len());
    eventually(async || asks() == Some(1)).await;
    mac.clock.advance_ms(aitvaras_store::access::ASK_LASTS_MS);
    // Any change makes it look at its devices, which it also does each minute.
    mac.core
        .set_setting("device.notifications", None, Some("false"), None)
        .await
        .unwrap();
    eventually(async || asks() == Some(0)).await;
}

/// A device that was removed after it asked, and one that comes back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_devices_request_is_gone() {
    let net = MemoryNetwork::new();
    let (server, user, new) = asking(&net).await;
    let (on_user, _a) = watch(&user, &server);
    new.core
        .on(&server.id())
        .unwrap()
        .ask_access()
        .await
        .unwrap();
    let asked = on_user.waits(&new).await;
    let old = new.id();
    user.core.unpair(&old).await.unwrap();
    eventually(async || {
        server.catch_up().await;
        server.standing_of(&old) == Standing::Removed
    })
    .await;
    eventually(async || on_user.row(&new).is_none()).await;
    let late = user
        .core
        .on(&server.id())
        .unwrap()
        .change_access(&old, true, Some(asked))
        .await;
    assert!(late.is_err());
    // It may not even ask any more.
    let ask = serde_json::json!({"type": "action", "action": {"type": "askAccess"}});
    assert!(answer(&new, &server, ask).await.is_err());
    assert!(!may(&new, &server).await);
}

/// A Mac can say yes itself: it shows the request on its own screen, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mac_shows_who_asks_to_use_it() {
    let net = MemoryNetwork::new();
    let (_server, mac, phone) = three(&net).await;
    let (on_phone, _a) = watch(&phone, &mac);
    on_phone
        .shows(&phone, |ask| ask == Some(AccessAsk::CanAsk))
        .await;
    assert!(on_phone.row(&phone).unwrap().allow_there);
    let on = phone.core.on(&mac.id()).unwrap();
    on.ask_access().await.unwrap();
    mac.says("\u{201c}Phone\u{201d} wants to use this device")
        .await;
    let rows = mac.core.device_access().await.unwrap();
    let row = rows.iter().find(|row| row.device == phone.id()).unwrap();
    let Some(AccessAsk::Waits { asked_ms }) = row.ask else {
        panic!("{row:?}");
    };
    mac.core
        .change_access(&phone.id(), true, Some(asked_ms), None)
        .await
        .unwrap();
    assert!(may(&phone, &mac).await);
    let said = mac.said();
    assert_eq!(
        said.iter().filter(|t| t.contains("wants to use")).count(),
        1
    );
}

/// A name the user chose reaches a device that never meets this one, in a
/// record this one signed; nobody else can rename it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_name_reaches_every_device() {
    let net = MemoryNetwork::new();
    let (server, mac, phone) = three(&net).await;
    let called = |at: &Peer, of: &str| {
        let of = of.to_owned();
        at.core
            .store()
            .read(move |conn| accepted::accepted(conn, &of))
            .unwrap()
            .unwrap()
            .name
    };
    let rename = async |name: &str| {
        let json = serde_json::to_string(name).unwrap();
        phone
            .core
            .set_setting(aitvaras_model::settings::id::NAME, None, Some(&json), None)
            .await
            .unwrap();
    };
    let arrives = async |name: &str| {
        eventually(async || {
            phone.catch_up().await;
            server.catch_up().await;
            mac.catch_up().await;
            called(&server, &phone.id()) == name && called(&mac, &phone.id()) == name
        })
        .await;
    };
    rename("Kitchen tablet").await;
    arrives("Kitchen tablet").await;
    rename("Hall tablet").await;
    arrives("Hall tablet").await;

    // The attack: another device signs a name for it, or replays its old one.
    let id = phone.id();
    let forged = server.signs(RecordKind::Role, &id, DeviceRole::Screen);
    let old: Vec<Signed> = {
        let id = id.clone();
        phone
            .core
            .store()
            .read(move |conn| accepted::proofs_about(conn, &id))
            .unwrap()
    };
    let mut changed = old
        .iter()
        .find(|r| r.kind == RecordKind::Role)
        .unwrap()
        .clone();
    changed.name = "Mac".into();
    changed.at_ms += 1;
    server.plant(vec![forged, changed]).await;
    nobody_accepts(&[&server, &mac], &"cd".repeat(32)).await;
    assert_eq!(called(&mac, &id), "Hall tablet");
    assert_eq!(called(&server, &id), "Hall tablet");

    // Empty again: what the system calls it.
    rename("").await;
    arrives("Phone").await;
}

/// Two devices with one name: the row says so wherever it's answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_named_like_another_one_is_marked() {
    let net = MemoryNetwork::new();
    let (server, user, new) = asking(&net).await;
    let json = serde_json::to_string("m\u{200b}A c").unwrap();
    new.core
        .set_setting(aitvaras_model::settings::id::NAME, None, Some(&json), None)
        .await
        .unwrap();
    let (on_user, _a) = watch(&user, &server);
    new.core
        .on(&server.id())
        .unwrap()
        .ask_access()
        .await
        .unwrap();
    eventually(async || {
        new.catch_up().await;
        on_user.row(&new).is_some_and(|row| row.same_name)
    })
    .await;
    assert_eq!(on_user.row(&new).unwrap().name, "mA c");
}

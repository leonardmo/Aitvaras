//! When a Mac listens (D9), over the real mesh: only while it shows a
//! pairing link, while a device that paired there waits, as long as the
//! user has no server, and while a device with a screen may use it (D35).
#![allow(clippy::unwrap_used)]

mod approving;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::accepted::DeviceRole;
use aitvaras_store::devices;
use aitvaras_testkit::RecordingNotifier;
use aitvaras_viewmodels::{AgentSource, Core, CoreConfig, DeviceKeyStore, KeyStoreError};
use approving::{joined, let_in};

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

#[derive(Default)]
struct Keys(Mutex<HashMap<String, Vec<u8>>>);

impl DeviceKeyStore for Keys {
    fn load(&self, name: String) -> Result<Option<Vec<u8>>, KeyStoreError> {
        Ok(self.0.lock().unwrap().get(&name).cloned())
    }
    fn store(&self, name: String, value: Vec<u8>) -> Result<(), KeyStoreError> {
        self.0.lock().unwrap().insert(name, value);
        Ok(())
    }
}

struct Mac {
    core: Arc<Core>,
    id: String,
    name: &'static str,
    keys: Arc<Keys>,
    dir: Arc<tempfile::TempDir>,
}

async fn start(name: &'static str, keys: Arc<Keys>, dir: Arc<tempfile::TempDir>) -> Mac {
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.frame = Duration::from_millis(1);
    config.agents = AgentSource::Disabled;
    config.home = Some(dir.path().join("home"));
    let core = Core::open(config, RecordingNotifier::new()).await.unwrap();
    let id = core
        .connect_devices(
            keys.clone(),
            dir.path().join("peers.json"),
            Arc::new(Info(name)),
        )
        .await
        .unwrap();
    Mac {
        core,
        id,
        name,
        keys,
        dir,
    }
}

async fn mac(name: &'static str) -> Mac {
    start(name, Arc::default(), Arc::new(tempfile::tempdir().unwrap())).await
}

impl Mac {
    /// Where `of` says it listens, as far as this one heard.
    fn addrs(&self, of: &Mac) -> Vec<std::net::SocketAddr> {
        let id = of.id.clone();
        self.core
            .store()
            .read(move |conn| devices::addresses(conn, &id))
            .unwrap()
    }

    async fn restart(self) -> Mac {
        self.core.shutdown().await;
        let (name, keys, dir) = (self.name, self.keys.clone(), self.dir.clone());
        drop(self);
        start(name, keys, dir).await
    }
}

async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn macs_reach_each_other_until_there_is_a_server() {
    let first = mac("First").await;
    let second = mac("Second").await;
    assert!(first.addrs(&first).is_empty(), "alone, it doesn't listen");

    // The first shows a link, the second pastes it.
    let offer = first.core.open_pairing().await.unwrap();
    second.core.pair(&offer.link).await.unwrap();
    joined(&first.core).await;
    joined(&second.core).await;
    // No server: both listen, and each knows where.
    eventually("the first listens", || !second.addrs(&first).is_empty()).await;
    eventually("the second listens", || !first.addrs(&second).is_empty()).await;

    // Its old port is still taken after this restart, so it listens at
    // another one and tells the others.
    let before = second.addrs(&first);
    let first = first.restart().await;
    eventually("the new address", || second.addrs(&first) != before).await;
    first.core.create_project("Garden").await.unwrap();
    eventually("a sync after the restart", || {
        second
            .core
            .store()
            .read(aitvaras_store::ops::list_projects)
            .unwrap()
            .iter()
            .any(|p| p.name == "Garden")
    })
    .await;

    // A third one pastes the first's link and waits for the second's OK.
    let third = mac("Third").await;
    let offer = first.core.open_pairing().await.unwrap();
    third.core.pair(&offer.link).await.unwrap();
    let_in(&second.core, &third.core).await;

    // With a server among them, nobody has to listen any more.
    let server = "5e".repeat(32);
    first
        .core
        .store()
        .write(move |ctx| ctx.accept_device(&server, Some(DeviceRole::Server), "Server", false))
        .await
        .unwrap();
    eventually("the first stops", || first.addrs(&first).is_empty()).await;
    assert!(!second.addrs(&second).is_empty(), "it knows no server");
    for mac in [&first, &second, &third] {
        mac.core.shutdown().await;
    }
}

/// Two of the user's devices that both know a server, so neither listens.
/// The server is never online: what they exchange, they do directly.
async fn two_with_a_server() -> (Mac, Mac, String) {
    let used = mac("Used").await;
    let user = mac("User").await;
    let offer = used.core.open_pairing().await.unwrap();
    user.core.pair(&offer.link).await.unwrap();
    joined(&used.core).await;
    joined(&user.core).await;
    eventually("the address", || !user.addrs(&used).is_empty()).await;
    let server = "5e".repeat(32);
    for mac in [&used, &user] {
        let server = server.clone();
        mac.core
            .store()
            .write(move |ctx| ctx.accept_device(&server, Some(DeviceRole::Server), "Server", false))
            .await
            .unwrap();
        eventually("no listener", || mac.addrs(mac).is_empty()).await;
    }
    (used, user, server)
}

/// Whether a connection to `mac` gets any answer from a key it never saw.
/// A listener ends the handshake; one that doesn't listen is offline.
async fn answers(mac: &Mac) -> bool {
    use aitvaras_mesh::{DeviceIdentity, MeshError, QuicConfig, QuicMesh, TrustStore};
    let stranger = DeviceIdentity::generate().unwrap();
    let anywhere = QuicConfig::outgoing_only(([0u16; 8], 0).into());
    let (stranger, _requests) = QuicMesh::start(stranger, TrustStore::new(), anywhere)
        .await
        .unwrap();
    let port = mac.core.network().await.unwrap().unwrap().port;
    let mut link = stranger.open_pairing(vec![([127, 0, 0, 1], port).into()]);
    link.listener = aitvaras_mesh::DeviceId::from_hex(&mac.id).unwrap();
    let error = stranger.pair(&link).await.unwrap_err();
    !matches!(error, MeshError::Offline(_))
}

/// "May use this device" needs a connection of its own, also with a server
/// that syncs both (D35).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mac_that_a_device_may_use_listens_beside_a_server() {
    let (used, user, _) = two_with_a_server().await;
    assert!(!answers(&used).await);
    let has_garden = |mac: &Mac| {
        let projects = mac.core.store().read(aitvaras_store::ops::list_projects);
        projects.unwrap().iter().any(|p| p.name == "Garden")
    };
    // Its connection from the pairing is gone, and it gets no new one.
    let user = user.restart().await;
    used.core.create_project("Garden").await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!has_garden(&user));

    used.core
        .set_device_access(&user.id, true, None)
        .await
        .unwrap();
    eventually("it listens", || !used.addrs(&used).is_empty()).await;
    assert!(answers(&used).await);
    // Only that one can have connected: it doesn't listen itself.
    eventually("the other one connects", || has_garden(&user)).await;
    assert!(user.addrs(&user).is_empty(), "nobody may use that one");

    // After a restart too.
    let used = used.restart().await;
    eventually("it listens again", || !used.addrs(&used).is_empty()).await;
    assert!(answers(&used).await);

    // The yes is taken back: nobody needs to reach it.
    used.core
        .set_device_access(&user.id, false, None)
        .await
        .unwrap();
    eventually("it stops", || used.addrs(&used).is_empty()).await;
    assert!(!answers(&used).await);
    for mac in [&used, &user] {
        mac.core.shutdown().await;
    }
}

/// Attacks: what else could make a Mac beside a server listen.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_yes_for_a_paired_screen_makes_a_mac_listen() {
    use aitvaras_model::settings::id;
    let (used, user, server) = two_with_a_server().await;
    let allow = async |device: &str, by: Option<&str>| {
        let by = by.map(|id| aitvaras_mesh::DeviceId::from_hex(id).unwrap());
        used.core.set_device_access(device, true, by.as_ref()).await
    };
    // The server can't say it, for itself or for another one.
    assert!(allow(&user.id, Some(&server)).await.is_err());
    assert!(allow(&server, Some(&server)).await.is_err());
    // A device that isn't paired can't be allowed.
    assert!(allow(&"ab".repeat(32), None).await.is_err());
    // A server that may use it listens itself.
    allow(&server, None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(used.addrs(&used).is_empty());
    assert!(!answers(&used).await);

    // "Reachable on" still says where: an address it doesn't have opens no
    // other.
    allow(&user.id, None).await.unwrap();
    eventually("it listens", || !used.addrs(&used).is_empty()).await;
    let gone = Some("[\"192.0.2.1\"]");
    used.core
        .set_setting(id::NETWORK_ADDRESSES, None, gone, None)
        .await
        .unwrap();
    eventually("no address left", || used.addrs(&used).is_empty()).await;
    assert!(!answers(&used).await);
    used.core
        .set_setting(id::NETWORK_ADDRESSES, None, None, None)
        .await
        .unwrap();
    eventually("all of them again", || !used.addrs(&used).is_empty()).await;

    // A removed device leaves nothing open, though it was allowed.
    used.core.unpair(&user.id).await.unwrap();
    eventually("it stops", || used.addrs(&used).is_empty()).await;
    assert!(!answers(&used).await);
    for mac in [&used, &user] {
        mac.core.shutdown().await;
    }
}

/// A link that was closed is dead, and the Mac doesn't answer any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_closed_link_leaves_nothing_listening() {
    let shows = mac("Shows").await;
    let pastes = mac("Pastes").await;
    let offer = shows.core.open_pairing().await.unwrap();
    shows.core.close_pairing();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let error = pastes.core.pair(&offer.link).await.unwrap_err().to_string();
        // Closed at once; a moment later nothing is there at all.
        if error.contains("offline") {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{error}");
    }
    assert!(shows.addrs(&shows).is_empty());
    shows.core.shutdown().await;
    pastes.core.shutdown().await;
}

/// "Reachable on" and "Port" (D9): set like any setting, applied at once,
/// kept over a restart, told to the others, and shown with why a port
/// can't be used.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_users_port_and_addresses_apply() {
    use aitvaras_model::settings::id;
    let first = mac("First").await;
    let second = mac("Second").await;
    let offer = first.core.open_pairing().await.unwrap();
    second.core.pair(&offer.link).await.unwrap();
    joined(&first.core).await;
    joined(&second.core).await;
    eventually("the first listens", || !second.addrs(&first).is_empty()).await;
    let before = first.core.network().await.unwrap().unwrap();
    assert!(before.all_networks && before.fixed_address.is_none());

    let set = async |mac: &Mac, setting: &str, value: String| {
        mac.core
            .set_setting(setting, None, Some(&value), None)
            .await
    };
    let held = std::net::UdpSocket::bind(("::", 0)).unwrap();
    let free = held.local_addr().unwrap().port();
    drop(held);
    for bad in ["80", "70000", "-1", "\"x\""] {
        let refused = set(&first, id::NETWORK_PORT, bad.into()).await;
        assert!(refused.is_err(), "{bad}");
    }
    set(&first, id::NETWORK_PORT, free.to_string())
        .await
        .unwrap();
    eventually("the second hears of the port", || {
        let told = second.addrs(&first);
        !told.is_empty() && told.iter().all(|a| a.port() == free)
    })
    .await;
    let first = first.restart().await;
    let now = first.core.network().await.unwrap().unwrap();
    // Its old socket may still hold the port right after the restart; then
    // it says so instead of failing.
    assert!(now.port == free || now.problem.is_some(), "{now:?}");

    // Only an address it doesn't have: nobody is told any, none answers.
    let gone = "[\"192.0.2.1\"]".to_owned();
    set(&first, id::NETWORK_ADDRESSES, gone).await.unwrap();
    eventually("no address left", || first.addrs(&first).is_empty()).await;
    let view = first.core.network().await.unwrap().unwrap();
    assert!(!view.all_networks);
    let missing = view.addresses.iter().find(|a| a.chosen).unwrap();
    assert_eq!(missing.label, aitvaras_viewmodels::AddressLabel::Missing);
    assert!(first.core.open_pairing().await.is_err(), "no link to show");
    for bad in ["[\"0.0.0.0\"]", "[\"example.org\"]", "[1]", "\"192.0.2.1\""] {
        let refused = set(&first, id::NETWORK_ADDRESSES, bad.into()).await;
        assert!(refused.is_err(), "{bad}");
    }
    for mac in [&first, &second] {
        mac.core.shutdown().await;
    }
}

/// Another program has the port this Mac kept from last time, for IPv4
/// only: it takes another one, and is reached over IPv4 (#416).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_kept_port_held_for_ipv4_is_replaced() {
    let held = std::net::UdpSocket::bind(("0.0.0.0", 0)).unwrap();
    let port = held.local_addr().unwrap().port();
    let dir = Arc::new(tempfile::tempdir().unwrap());
    let kept = dir.path().join("port");
    std::fs::write(&kept, port.to_string()).unwrap();
    let first = start("First", Arc::default(), dir).await;
    let now = first.core.network().await.unwrap().unwrap().port;
    assert_ne!(now, port);
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), now.to_string());

    let second = mac("Second").await;
    let offer = first.core.open_pairing().await.unwrap();
    let mut link = aitvaras_mesh::PairingLink::parse(&offer.link).unwrap();
    link.addrs = vec![([127, 0, 0, 1], now).into()];
    second.core.pair(&link.encode()).await.unwrap();
    joined(&first.core).await;
    joined(&second.core).await;
    for mac in [&first, &second] {
        mac.core.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_taken_port_is_said_and_the_earlier_one_stays() {
    use aitvaras_model::settings::id;
    let mac = mac("Mac").await;
    let before = mac.core.network().await.unwrap().unwrap().port;
    let taken = std::net::UdpSocket::bind(("::", 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    mac.core
        .set_setting(id::NETWORK_PORT, None, Some(&port.to_string()), None)
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let view = mac.core.network().await.unwrap().unwrap();
        assert_eq!(view.port, before);
        if view.problem.is_some_and(|p| p.contains(&port.to_string())) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "never said");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    mac.core.shutdown().await;
}

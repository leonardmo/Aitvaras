//! When a Mac listens (D9), over the real mesh: only while it shows a
//! pairing link, while a device that paired there waits, as long as the
//! user has no server, and while a device with a screen may use it (D35).
//! And what a device can do on a Mac with that yes, and without it.
#![allow(clippy::unwrap_used)]

mod approving;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::accepted::DeviceRole;
use aitvaras_store::devices;
use aitvaras_testkit::RecordingNotifier;
use aitvaras_viewmodels::{
    AgentSource, ChatAgent, Core, CoreConfig, CoreError, DeviceKeyStore, KeyStoreError,
};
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
    usable: bool,
}

async fn start(name: &'static str, keys: Arc<Keys>, dir: Arc<tempfile::TempDir>) -> Mac {
    start_as(name, keys, dir, true).await
}

/// `usable` is false for a phone.
async fn start_as(
    name: &'static str,
    keys: Arc<Keys>,
    dir: Arc<tempfile::TempDir>,
    usable: bool,
) -> Mac {
    std::fs::create_dir_all(dir.path().join("home/Documents")).unwrap();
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
            usable,
        )
        .await
        .unwrap();
    Mac {
        core,
        id,
        name,
        keys,
        dir,
        usable,
    }
}

async fn phone(name: &'static str) -> Mac {
    let dir = Arc::new(tempfile::tempdir().unwrap());
    start_as(name, Arc::default(), dir, false).await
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
        let usable = self.usable;
        drop(self);
        start_as(name, keys, dir, usable).await
    }
}

async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(50);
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
    beside_a_server(mac("Used").await, mac("User").await).await
}

async fn beside_a_server(used: Mac, user: Mac) -> (Mac, Mac, String) {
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
    // As when its app comes to the front; by itself it looks once a minute.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(50);
    while !has_garden(&user) {
        assert!(tokio::time::Instant::now() < deadline, "it never connects");
        user.core.look_for_devices().await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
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

#[derive(Default)]
struct Rows(Mutex<Vec<aitvaras_viewmodels::DeviceRow>>);

impl aitvaras_viewmodels::DevicesListener for Rows {
    fn on_patches(&self, patches: Vec<aitvaras_viewmodels::DevicesPatch>) {
        for aitvaras_viewmodels::DevicesPatch::Reset { devices } in patches {
            *self.0.lock().unwrap() = devices;
        }
    }
}

fn general() -> String {
    aitvaras_model::ProjectId::GENERAL.to_string()
}

fn chats(mac: &Mac) -> usize {
    let all = |conn: &rusqlite::Connection| {
        Ok(conn.query_row("SELECT count(*) FROM chats", [], |row| row.get::<_, i64>(0))?)
    };
    usize::try_from(mac.core.store().read(all).unwrap()).unwrap()
}

/// What `user` gets from each way to use `used`: folders, a chat, a
/// setting, an approval, a sign-in and access for another device.
async fn tries(user: &Mac, used: &Mac) -> Vec<(&'static str, Result<(), CoreError>)> {
    use aitvaras_model::settings::id;
    let on = user.core.on(&used.id).unwrap();
    let agent = ChatAgent::ClaudeCode;
    let card = "00000000-0000-4000-8000-000000000001";
    vec![
        ("folders", on.list_folder(None, false).await.map(drop)),
        (
            "chat",
            on.start_chat(&general(), agent, "Hi").await.map(drop),
        ),
        ("setting", on.set_setting(id::NETWORK_PORT, None).await),
        ("approve", on.approve(card, false).await),
        ("agent", on.add_agent(agent, "Mine").await),
        ("access", on.set_access(&user.id, true).await),
    ]
}

/// "May use this device" does on a Mac what it says, also beside a server
/// (D35), and nothing once it's taken back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_allowed_device_uses_a_mac_until_the_yes_is_taken_back() {
    let (used, user, _) = beside_a_server(mac("Used").await, phone("Phone").await).await;
    used.core
        .set_device_access(&user.id, true, None)
        .await
        .unwrap();
    let on = user.core.on(&used.id).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let folders = loop {
        match on.list_folder(None, false).await {
            Ok(listing) => break listing,
            Err(error) => assert!(tokio::time::Instant::now() < deadline, "{error}"),
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(format!("{folders:?}").contains("Documents"));
    on.start_chat(&general(), ChatAgent::ClaudeCode, "Hi")
        .await
        .unwrap();
    assert_eq!(chats(&used), 1);
    // The yes goes one way.
    assert!(
        used.core
            .on(&user.id)
            .unwrap()
            .list_folder(None, false)
            .await
            .is_err()
    );

    used.core
        .set_device_access(&user.id, false, None)
        .await
        .unwrap();
    for (what, result) in tries(&user, &used).await {
        assert!(result.is_err(), "{what} still works");
    }
    assert_eq!(chats(&used), 1);
    for mac in [&used, &user] {
        mac.core.shutdown().await;
    }
}

/// Attack: a paired device without the yes reaches a Mac, since there is
/// no server, and asks for everything. It can't help itself to the yes
/// either.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paired_device_without_the_yes_cant_use_a_mac() {
    let used = mac("Used").await;
    let user = mac("User").await;
    let offer = used.core.open_pairing().await.unwrap();
    user.core.pair(&offer.link).await.unwrap();
    joined(&used.core).await;
    joined(&user.core).await;
    eventually("the address", || !user.addrs(&used).is_empty()).await;
    for (what, result) in tries(&user, &used).await {
        let error = result.expect_err(what);
        assert!(
            !matches!(error, CoreError::Unreachable { .. }),
            "{what}: {error}"
        );
        if what != "access" {
            assert!(
                matches!(error, CoreError::NotAllowed { .. }),
                "{what}: {error}"
            );
        }
    }
    assert_eq!(chats(&used), 0);
    let id = user.id.clone();
    let may = move |conn: &rusqlite::Connection| aitvaras_store::access::may_use(conn, &id);
    assert!(!used.core.store().read(may).unwrap());
    for mac in [&used, &user] {
        mac.core.shutdown().await;
    }
}

/// A phone can't be used, whatever its list says: the yes neither makes it
/// listen beside a server nor gives anyone its screens.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_phone_is_never_used() {
    let used = phone("Phone").await;
    let user = mac("Mac").await;
    let offer = user.core.open_pairing().await.unwrap();
    used.core.pair(&offer.link).await.unwrap();
    joined(&used.core).await;
    joined(&user.core).await;
    used.core
        .set_device_access(&user.id, true, None)
        .await
        .unwrap();
    eventually("the address", || !user.addrs(&used).is_empty()).await;
    for (what, result) in tries(&user, &used).await {
        let refused = matches!(result, Err(CoreError::NotAllowed { .. }));
        assert!(what == "access" || refused, "{what}: {result:?}");
    }
    // It says so too, so the other apps show it as not allowed.
    user.core.look_for_devices().await;
    let seen = Arc::new(Rows::default());
    let _rows = user.core.subscribe_devices(seen.clone());
    eventually("it says that it can't be used", || {
        let rows = seen.0.lock().unwrap();
        rows.iter()
            .any(|r| r.id == used.id && r.may_use == Some(false))
    })
    .await;
    // It takes no chat that nobody could use there.
    let chat = user
        .core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Stay")
        .await
        .unwrap();
    // Whether it says no now or once the turn is over: the chat stays.
    let options = aitvaras_viewmodels::MoveOptions::default();
    let _ = user.core.move_chat(&chat, &used.id, options).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!((chats(&used), chats(&user)), (0, 1), "it moved to a phone");
    let server = "5e".repeat(32);
    used.core
        .store()
        .write(move |ctx| ctx.accept_device(&server, Some(DeviceRole::Server), "Server", false))
        .await
        .unwrap();
    eventually("it stops", || used.addrs(&used).is_empty()).await;
    assert!(!answers(&used).await);
    for mac in [&used, &user] {
        mac.core.shutdown().await;
    }
}

/// A Mac the user removed on another device closes, though its old list
/// still holds a yes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_mac_stops_listening() {
    let (used, user, _) = two_with_a_server().await;
    used.core
        .set_device_access(&user.id, true, None)
        .await
        .unwrap();
    eventually("it listens", || !used.addrs(&used).is_empty()).await;
    let on = user.core.on(&used.id).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while let Err(error) = on.list_folder(None, false).await {
        assert!(tokio::time::Instant::now() < deadline, "{error}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    user.core.unpair(&used.id).await.unwrap();
    eventually("it hears of it", || {
        let by = used.core.store().read(aitvaras_store::accepted::removed_by);
        by.unwrap().is_some()
    })
    .await;
    eventually("it stops", || used.addrs(&used).is_empty()).await;
    assert!(!answers(&used).await);
    let used = used.restart().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!answers(&used).await, "also after a restart");
    for mac in [&used, &user] {
        mac.core.shutdown().await;
    }
}

/// One that didn't say yet what it is may be a server: its yes alone opens
/// nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_kind_of_device_opens_nothing() {
    let (used, user, _) = two_with_a_server().await;
    let id = user.id.clone();
    used.core
        .store()
        .write(move |ctx| {
            ctx.conn().execute(
                "UPDATE accepted_devices SET role = NULL WHERE mesh_id = ?1",
                [&id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    used.core
        .set_device_access(&user.id, true, None)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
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
    for bad in ["80", "70000", "-1", "\"x\""] {
        let refused = set(&first, id::NETWORK_PORT, bad.into()).await;
        assert!(refused.is_err(), "{bad}");
    }
    // Another test may take a free port before this Mac does: then the next.
    let free = 'free: loop {
        let held = std::net::UdpSocket::bind(("::", 0)).unwrap();
        let free = held.local_addr().unwrap().port();
        drop(held);
        set(&first, id::NETWORK_PORT, free.to_string())
            .await
            .unwrap();
        loop {
            let view = first.core.network().await.unwrap().unwrap();
            if view.port == free {
                break 'free free;
            }
            if view.problem.is_some_and(|p| p.contains(&free.to_string())) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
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

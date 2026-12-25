//! A Mac that pastes another Mac's link, with a server among the user's
//! devices, and is away when the approval lands (D9, "Listening").
#![allow(clippy::unwrap_used)]

mod approving;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::accepted::{self, DeviceRole};
use aitvaras_store::devices;
use aitvaras_testkit::RecordingNotifier;
use aitvaras_viewmodels::{
    AgentSource, Core, CoreConfig, DeviceKeyStore, GroupState, KeyStoreError,
};
use approving::{joined, shown};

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
            true,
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
    fn addrs(&self, of: &Mac) -> Vec<std::net::SocketAddr> {
        let id = of.id.clone();
        self.core
            .store()
            .read(move |conn| devices::addresses(conn, &id))
            .unwrap()
    }

    fn accepts(&self, id: &str) -> bool {
        let id = id.to_owned();
        self.core
            .store()
            .read(move |conn| Ok(accepted::group(conn)?.iter().any(|d| d.mesh_id == id)))
            .unwrap()
    }
}

async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mac_approved_while_it_was_away_still_gets_in() {
    let first = mac("First").await;
    let second = mac("Second").await;
    let offer = first.core.open_pairing().await.unwrap();
    second.core.pair(&offer.link).await.unwrap();
    joined(&first.core).await;
    joined(&second.core).await;
    eventually("the first listens", || !second.addrs(&first).is_empty()).await;
    eventually("the second listens", || !first.addrs(&second).is_empty()).await;

    // A server among them: neither has to listen; their connection stays.
    let server = "5e".repeat(32);
    for mac in [&first, &second] {
        let server = server.clone();
        mac.core
            .store()
            .write(move |ctx| ctx.accept_device(&server, Some(DeviceRole::Server), "Server", false))
            .await
            .unwrap();
    }
    eventually("the first stops", || first.addrs(&first).is_empty()).await;
    eventually("the second stops", || second.addrs(&second).is_empty()).await;

    // A third pastes the first's link and waits for the second's OK.
    let third = mac("Third").await;
    let offer = first.core.open_pairing().await.unwrap();
    third.core.pair(&offer.link).await.unwrap();
    let GroupState::Waiting { code, on } = third.core.group_state().await.unwrap() else {
        panic!("it doesn't wait: {:?}", third.core.group_state().await);
    };
    assert_eq!(on, vec!["Second".to_owned()]);
    let third_id = third.id.clone();

    // The third is away (lid closed, app quit) when the user says yes.
    let (name, keys, dir) = (third.name, third.keys.clone(), third.dir.clone());
    third.core.shutdown().await;
    drop(third);

    let device = shown(&second.core, &code).await;
    assert!(device.can_approve);
    assert!(
        second
            .core
            .approve_device(&device.id, device.has_screen)
            .await
            .unwrap()
    );
    eventually("the first accepts the third", || first.accepts(&third_id)).await;
    // The first still listens: the third hasn't heard yet.
    assert!(!first.addrs(&first).is_empty());

    // The third comes back and asks the Mac it paired with.
    let third = start(name, keys, dir).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        let state = third.core.group_state().await.unwrap();
        if state == GroupState::Member {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the third never got in: {state:?}; first listens at {:?}",
            first.addrs(&first)
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    for mac in [&first, &second, &third] {
        mac.core.shutdown().await;
    }
}

/// The same devices, but the third stays connected while the user
/// says yes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mac_that_stays_connected_gets_in() {
    let first = mac("First").await;
    let second = mac("Second").await;
    let offer = first.core.open_pairing().await.unwrap();
    second.core.pair(&offer.link).await.unwrap();
    joined(&first.core).await;
    joined(&second.core).await;
    eventually("the first listens", || !second.addrs(&first).is_empty()).await;
    eventually("the second listens", || !first.addrs(&second).is_empty()).await;
    let server = "5e".repeat(32);
    for mac in [&first, &second] {
        let server = server.clone();
        mac.core
            .store()
            .write(move |ctx| ctx.accept_device(&server, Some(DeviceRole::Server), "Server", false))
            .await
            .unwrap();
    }
    eventually("the first stops", || first.addrs(&first).is_empty()).await;
    eventually("the second stops", || second.addrs(&second).is_empty()).await;
    let third = mac("Third").await;
    let offer = first.core.open_pairing().await.unwrap();
    third.core.pair(&offer.link).await.unwrap();
    let GroupState::Waiting { code, .. } = third.core.group_state().await.unwrap() else {
        panic!("it doesn't wait");
    };
    let device = shown(&second.core, &code).await;
    assert!(
        second
            .core
            .approve_device(&device.id, device.has_screen)
            .await
            .unwrap()
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while third.core.group_state().await.unwrap() != GroupState::Member {
        assert!(tokio::time::Instant::now() < deadline, "control failed too");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for mac in [&first, &second, &third] {
        mac.core.shutdown().await;
    }
}

/// The other way round: a new Mac shows its link, a Mac of the user's
/// pastes it, and the new one waits for the OK on a third. It stays
/// reachable while it waits, so it hears the answer also after the
/// connection dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_mac_that_showed_its_link_hears_the_answer() {
    let first = mac("First").await;
    let second = mac("Second").await;
    let offer = first.core.open_pairing().await.unwrap();
    second.core.pair(&offer.link).await.unwrap();
    joined(&first.core).await;
    joined(&second.core).await;

    let new = mac("New").await;
    let offer = new.core.open_pairing().await.unwrap();
    first.core.pair(&offer.link).await.unwrap();
    let GroupState::Waiting { code, .. } = new.core.group_state().await.unwrap() else {
        panic!("it doesn't wait: {:?}", new.core.group_state().await);
    };
    let new_id = new.id.clone();
    let device = shown(&second.core, &code).await;

    // The old socket keeps its port in this process, so the first comes
    // back on a new one the second doesn't know. It then has to dial the
    // second itself, and so must have heard where that one listens.
    eventually("the first knows the way to the second", || {
        !first.addrs(&second).is_empty()
    })
    .await;

    // The first restarts (sleep, an update): the connection is gone.
    let (name, keys, dir) = (first.name, first.keys.clone(), first.dir.clone());
    first.core.shutdown().await;
    drop(first);
    let first = start(name, keys, dir).await;

    assert!(
        second
            .core
            .approve_device(&device.id, device.has_screen)
            .await
            .unwrap()
    );
    eventually("the first accepts it", || first.accepts(&new_id)).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
    loop {
        let state = new.core.group_state().await.unwrap();
        if state == GroupState::Member {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the new one never got in: {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    for mac in [&first, &second, &new] {
        mac.core.shutdown().await;
    }
}

/// A device turned down elsewhere keeps no Mac listening for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turned_down_device_keeps_no_mac_listening() {
    let first = mac("First").await;
    let second = mac("Second").await;
    let offer = first.core.open_pairing().await.unwrap();
    second.core.pair(&offer.link).await.unwrap();
    joined(&first.core).await;
    joined(&second.core).await;
    let server = "5e".repeat(32);
    for mac in [&first, &second] {
        let server = server.clone();
        mac.core
            .store()
            .write(move |ctx| ctx.accept_device(&server, Some(DeviceRole::Server), "Server", false))
            .await
            .unwrap();
    }
    eventually("the first stops", || first.addrs(&first).is_empty()).await;

    let third = mac("Third").await;
    let offer = first.core.open_pairing().await.unwrap();
    third.core.pair(&offer.link).await.unwrap();
    let GroupState::Waiting { code, .. } = third.core.group_state().await.unwrap() else {
        panic!("it doesn't wait");
    };
    third.core.shutdown().await;
    drop(third);
    let device = shown(&second.core, &code).await;
    second.core.unpair(&device.id).await.unwrap();
    // The link is used up and nothing waits here any more.
    first.core.close_pairing();
    eventually("the first stops again", || first.addrs(&first).is_empty()).await;
    for mac in [&first, &second] {
        mac.core.shutdown().await;
    }
}

//! The peer protocol over the in-memory mesh: replication through a
//! meeting point, version exchange, and remote calls that pass the
//! receiving peer's policy (including the attacks on them).

use std::sync::Arc;
use std::time::Duration;

use aitvaras_mesh::{DeviceId, MemoryMesh, MemoryNetwork, Mesh};
use aitvaras_model::{CardState, NoNotifier, Risk};
use aitvaras_peer::protocol::{Envelope, ProtocolVersion, Request, Response};
use aitvaras_peer::{
    Compatibility, PROTOCOL, PeerClient, PeerHost, PeerServer, ProtocolError, StatusReport,
    UPDATE_TOOL, compatibility,
};
use aitvaras_policy::{Engine, ToolRegistry};
use aitvaras_store::ops::list_projects;
use aitvaras_store::{Store, StoreConfig, approvals};
use aitvaras_testkit::{FakeTool, ManualClock, SequentialIds};

const DEADLINE: Duration = Duration::from_secs(5);

#[derive(Debug)]
struct Host;

impl PeerHost for Host {
    fn app_version(&self) -> String {
        "9.9.9".into()
    }
    fn status(&self) -> StatusReport {
        StatusReport {
            schema_version: 3,
            ..StatusReport::default()
        }
    }
}

struct Node {
    _dir: tempfile::TempDir,
    store: Store,
    mesh: MemoryMesh,
    engine: Arc<Engine>,
    update: Arc<FakeTool>,
}

fn id(n: u8) -> DeviceId {
    DeviceId::from_hex(&format!("{n:02x}").repeat(32)).expect("id")
}

fn node(
    net: &MemoryNetwork,
    n: u8,
) -> (Node, tokio::sync::mpsc::Receiver<aitvaras_mesh::Incoming>) {
    let dir = tempfile::tempdir().expect("dir");
    let store = Store::open(StoreConfig {
        path: dir.path().join("aitvaras.db"),
        clock: ManualClock::new(),
        ids: SequentialIds::with_prefix(u64::from(n)),
        readers: 2,
    })
    .expect("store");
    let update = FakeTool::new(UPDATE_TOOL, Risk::Confirmable);
    let mut tools = ToolRegistry::new();
    tools.register(update.clone());
    let engine = Engine::new(store.clone(), tools, Arc::new(NoNotifier));
    let (mesh, rx) = net.join(id(n));
    (
        Node {
            _dir: dir,
            store,
            mesh,
            engine,
            update,
        },
        rx,
    )
}

/// Serves `node`'s inbox with the peer protocol until the test ends.
fn serve(node: &Node, mut rx: tokio::sync::mpsc::Receiver<aitvaras_mesh::Incoming>) {
    let server = Arc::new(PeerServer::new(
        node.store.clone(),
        node.engine.clone(),
        Arc::new(Host),
    ));
    tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            let server = server.clone();
            tokio::spawn(async move {
                let reply = server.handle(msg.from, &msg.body).await;
                msg.reply(reply);
            });
        }
    });
}

fn client(node: &Node, to: &Node) -> PeerClient {
    PeerClient::new(Arc::new(node.mesh.clone()), to.mesh.local_id(), DEADLINE)
}

async fn pair(joiner: &Node, listener: &Node) {
    let link = listener.mesh.open_pairing();
    joiner.mesh.pair(&link).await.expect("pair");
}

fn project_names(store: &Store) -> Vec<String> {
    let mut names: Vec<String> = store
        .read(list_projects)
        .expect("projects")
        .into_iter()
        .map(|p| p.name)
        .collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_converge_through_the_server() {
    let net = MemoryNetwork::new();
    let (server, rx) = node(&net, 1);
    serve(&server, rx);
    let (mac, _rx_mac) = node(&net, 2);
    let (phone, _rx_phone) = node(&net, 3);
    pair(&mac, &server).await;
    pair(&phone, &server).await;

    let (version, compat) = client(&mac, &server).hello("1.0.0").await.expect("hello");
    assert_eq!((version.as_str(), compat), ("9.9.9", Compatibility::Same));

    mac.store
        .write(|ctx| ctx.create_project("From the Mac").map(drop))
        .await
        .expect("write");
    phone
        .store
        .write(|ctx| ctx.create_project("From the phone").map(drop))
        .await
        .expect("write");

    let first = client(&mac, &server).sync(&mac.store).await.expect("sync");
    assert!(first.pushed > 0 && first.pulled == 0, "{first:?}");
    client(&phone, &server)
        .sync(&phone.store)
        .await
        .expect("sync");
    client(&mac, &server).sync(&mac.store).await.expect("sync");

    let all = vec!["From the Mac".to_owned(), "From the phone".to_owned()];
    assert_eq!(project_names(&server.store), all);
    assert_eq!(project_names(&mac.store), all);
    assert_eq!(project_names(&phone.store), all);

    // Nothing left to move.
    let again = client(&phone, &server)
        .sync(&phone.store)
        .await
        .expect("sync");
    assert_eq!((again.pulled, again.pushed), (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unpaired_or_revoked_device_gets_nothing_and_creates_no_card() {
    let net = MemoryNetwork::new();
    let (server, rx) = node(&net, 1);
    serve(&server, rx);
    let (stranger, _rx1) = node(&net, 4);
    let (old, _rx2) = node(&net, 5);
    pair(&old, &server).await;

    // Pins on the stranger's side alone don't help: the server refuses it.
    stranger.mesh.trust().pin(server.mesh.local_id());
    let err = client(&stranger, &server)
        .start_update()
        .await
        .expect_err("stranger");
    assert!(matches!(err, ProtocolError::Mesh(_)), "{err}");

    server.mesh.trust().revoke(&old.mesh.local_id());
    let err = client(&old, &server)
        .start_update()
        .await
        .expect_err("revoked");
    assert!(matches!(err, ProtocolError::Mesh(_)), "{err}");
    let err = client(&old, &server)
        .sync(&old.store)
        .await
        .expect_err("revoked");
    assert!(matches!(err, ProtocolError::Mesh(_)), "{err}");

    let pending = server.store.read(approvals::pending).expect("pending");
    assert!(pending.is_empty());
    assert_eq!(server.update.runs(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_update_waits_for_a_card_and_a_replayed_answer_runs_nothing_twice() {
    let net = MemoryNetwork::new();
    let (server, rx) = node(&net, 1);
    serve(&server, rx);
    let (mac, _rx) = node(&net, 2);
    pair(&mac, &server).await;
    let mac_client = client(&mac, &server);

    let card = mac_client.start_update().await.expect("card");
    assert_eq!(server.update.runs(), 0, "nothing runs before approval");
    let stored = server
        .store
        .read(|conn| approvals::get(conn, aitvaras_model::CardId(card)))
        .expect("read")
        .expect("card exists");
    assert_eq!(stored.state, CardState::Pending);
    assert_eq!(stored.risk, Risk::Confirmable);
    // The executing peer records the device, not the caller's claim.
    assert_eq!(
        stored.provenance.device.as_deref(),
        Some(server.store.device_hex().as_str())
    );

    mac_client.decide(card, true).await.expect("approve");
    wait_for(|| server.update.runs() == 1).await;

    // The same answer again (a replay) is refused and runs nothing.
    let err = mac_client.decide(card, true).await.expect_err("replay");
    assert!(err.to_string().contains("already answered"), "{err}");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(server.update.runs(), 1);

    // A denied card never runs.
    let second = mac_client.start_update().await.expect("card");
    mac_client.decide(second, false).await.expect("deny");
    let err = mac_client
        .decide(second, true)
        .await
        .expect_err("after deny");
    assert!(err.to_string().contains("already answered"), "{err}");
    assert_eq!(server.update.runs(), 1);

    // A card id that doesn't exist.
    let err = mac_client
        .decide(uuid::Uuid::from_u128(42), true)
        .await
        .expect_err("bogus");
    assert!(matches!(err, ProtocolError::Remote(_)), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_different_major_version_syncs_nothing() {
    let net = MemoryNetwork::new();
    let (server, rx) = node(&net, 1);
    serve(&server, rx);
    let (mac, _rx) = node(&net, 2);
    pair(&mac, &server).await;
    server
        .store
        .write(|ctx| ctx.create_project("Secret plans").map(drop))
        .await
        .expect("write");

    let newer = ProtocolVersion {
        major: PROTOCOL.major + 1,
        minor: 0,
    };
    let send = |body: Vec<u8>| {
        let mesh = mac.mesh.clone();
        let to = server.mesh.local_id();
        async move {
            let reply = mesh.request(to, body, DEADLINE).await.expect("reply");
            serde_json::from_slice::<Envelope<Response>>(&reply)
                .expect("envelope")
                .body
        }
    };
    let pull = Envelope {
        protocol: newer,
        body: Request::SyncPull { vector: vec![] },
    };
    assert!(matches!(
        send(serde_json::to_vec(&pull).expect("json")).await,
        Response::UpdateNeeded { .. }
    ));
    // A body this version can't even parse still gets "update needed".
    let future = br#"{"protocol":{"major":99,"minor":0},"body":{"type":"somethingNew"}}"#;
    assert!(matches!(
        send(future.to_vec()).await,
        Response::UpdateNeeded { .. }
    ));
    // Hello still works, and says which side must update.
    let hello = Envelope {
        protocol: newer,
        body: Request::Hello {
            app_version: "2.0.0".into(),
        },
    };
    match send(serde_json::to_vec(&hello).expect("json")).await {
        Response::Hello { compatibility, .. } => {
            assert_eq!(compatibility, Compatibility::UpdateNeeded);
        }
        other => panic!("{other:?}"),
    }
    // Garbage is an error, not a crash.
    assert!(matches!(
        send(b"\xff\x00garbage".to_vec()).await,
        Response::Error { .. }
    ));
    let bad_op = br#"{"protocol":{"major":1,"minor":0},"body":{"type":"syncPush","ops":[{"id":"00000000-0000-0000-0000-000000000001","ts":{"wall":1,"counter":0,"device":"zz"},"kind":"project","entity":"00000000-0000-0000-0000-000000000002","field":"name","value":"x"}]}}"#;
    assert!(matches!(
        send(bad_op.to_vec()).await,
        Response::Error { .. }
    ));
}

#[test]
fn compatibility_follows_d9() {
    let v = |major, minor| ProtocolVersion { major, minor };
    assert_eq!(compatibility(v(1, 0), v(1, 0)), Compatibility::Same);
    assert_eq!(
        compatibility(v(1, 0), v(1, 2)),
        Compatibility::UpdateAvailable
    );
    assert_eq!(compatibility(v(1, 2), v(1, 0)), Compatibility::OtherIsOlder);
    assert_eq!(compatibility(v(1, 9), v(2, 0)), Compatibility::UpdateNeeded);
}

async fn wait_for(mut done: impl FnMut() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("condition not reached");
}

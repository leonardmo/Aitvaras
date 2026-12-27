//! The peer protocol over the in-memory mesh: replication through a
//! meeting point, version exchange, and remote calls that pass the
//! receiving peer's policy (including the attacks on them).

use std::sync::Arc;
use std::time::Duration;

use aitvaras_mesh::{DeviceId, MemoryMesh, MemoryNetwork, Mesh};
use aitvaras_model::{CardState, NoNotifier, Risk};
use aitvaras_peer::protocol::{Envelope, ProtocolVersion, Request, Response, WireOp};
use aitvaras_peer::{
    Compatibility, PROTOCOL, PeerClient, PeerHost, PeerServer, ProtocolError, StatusReport,
    UPDATE_TOOL, compatibility,
};
use aitvaras_policy::{Engine, ToolRegistry};
use aitvaras_store::ops::list_projects;
use aitvaras_store::replication::clock_off_devices;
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
    clock: Arc<ManualClock>,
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
    let clock = ManualClock::new();
    let store = Store::open(StoreConfig {
        path: dir.path().join("aitvaras.db"),
        clock: clock.clone(),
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
            clock,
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
    accept(joiner, listener).await;
    accept(listener, joiner).await;
}

/// `node` accepts `other` and lets it use it, as if the user said so.
async fn accept(node: &Node, other: &Node) {
    let id = other.mesh.local_id().to_hex();
    let me = node.mesh.local_id().to_hex();
    node.store
        .write(move |ctx| {
            ctx.accept_device(&id, None, "", false)?;
            ctx.set_access(&me, None, &id, true, None)
        })
        .await
        .expect("accept");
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
async fn quarantine_keeps_pull_and_push_moving_across_batches() {
    let net = MemoryNetwork::new();
    let (sender, sender_rx) = node(&net, 1);
    serve(&sender, sender_rx);
    let (receiver, receiver_rx) = node(&net, 2);
    serve(&receiver, receiver_rx);
    let (healthy, _healthy_rx) = node(&net, 3);
    pair(&receiver, &sender).await;
    pair(&healthy, &sender).await;

    healthy
        .store
        .write(|ctx| ctx.create_project("Healthy"))
        .await
        .unwrap();
    client(&healthy, &sender)
        .sync(&healthy.store)
        .await
        .unwrap();
    // Two ops per project. Force a second page even though the receiver
    // can't apply any of the future ops on the first page.
    let jump_ms = 3 * 3_600_000;
    sender.clock.advance_ms(jump_ms);
    sender
        .store
        .write(|ctx| {
            for i in 0..130 {
                ctx.create_project(&format!("Future {i}"))?;
            }
            Ok(())
        })
        .await
        .unwrap();

    let receiver_to_sender = client(&receiver, &sender);
    assert_eq!(
        receiver_to_sender
            .sync(&receiver.store)
            .await
            .unwrap()
            .pulled,
        2
    );
    assert_eq!(project_names(&receiver.store), vec!["Healthy"]);
    assert_eq!(
        receiver.store.read(clock_off_devices).unwrap(),
        vec![sender.store.device()]
    );

    // Replayed pushes have no effect on the registers or warning.
    let sender_to_receiver = client(&sender, &receiver);
    assert_eq!(
        sender_to_receiver.sync(&sender.store).await.unwrap().pushed,
        260
    );
    let report = sender_to_receiver.status().await.unwrap();
    assert_eq!(report.sync_device, Some(receiver.store.device_hex()));
    assert_eq!(report.clock_off_devices, vec![sender.store.device_hex()]);

    // An unrepresentable wall time is malformed, independent of skew.
    let mut invalid = WireOp::from(&sender.store.read(aitvaras_store::ops::all_ops).unwrap()[0]);
    invalid.ts.wall = u64::MAX;
    let reply = sender
        .mesh
        .request(
            receiver.mesh.local_id(),
            Envelope::new(Request::SyncPush { ops: vec![invalid] }).encode(),
            DEADLINE,
        )
        .await
        .unwrap();
    let reply: Envelope<Response> = serde_json::from_slice(&reply).unwrap();
    assert!(
        matches!(reply.body, Response::Error { message } if message.contains("operation wall time"))
    );

    receiver.clock.advance_ms(jump_ms);
    assert!(
        sender_to_receiver
            .status()
            .await
            .unwrap()
            .clock_off_devices
            .is_empty()
    );
    assert_eq!(project_names(&receiver.store), project_names(&sender.store));
    assert_eq!(
        receiver_to_sender
            .sync(&receiver.store)
            .await
            .unwrap()
            .pulled,
        0
    );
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
    server.mesh.trust().revoke(&old.mesh.local_id());
    for peer in [&stranger, &old] {
        let client = client(peer, &server);
        let err = client.start_update().await.expect_err("update");
        assert!(matches!(err, ProtocolError::Mesh(_)), "{err}");
        let err = client.sync(&peer.store).await.expect_err("sync");
        assert!(matches!(err, ProtocolError::Mesh(_)), "{err}");
        let err = client.status().await.expect_err("status");
        assert!(matches!(err, ProtocolError::Mesh(_)), "{err}");
    }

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

/// Attack: a device in a phone's list asks it to approve a card and to
/// update. A phone can't be used, whatever its list says (D35).
#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_cant_be_used_takes_no_answer_and_no_update() {
    let net = MemoryNetwork::new();
    let (phone, _rx) = node(&net, 1);
    let (mac, _rx_mac) = node(&net, 2);
    pair(&mac, &phone).await;
    let serving = |usable| {
        let (store, engine) = (phone.store.clone(), phone.engine.clone());
        PeerServer::new(store, engine, Arc::new(Host)).usable(usable)
    };
    let ask = async |server: &PeerServer, request: Request| {
        let body = Envelope::new(request).encode();
        let reply = server.handle(mac.mesh.local_id(), &body).await;
        let reply: Envelope<Response> = serde_json::from_slice(&reply).expect("reply");
        reply.body
    };
    // The list does let it in: only what kind of device this is says no.
    let Response::CardCreated { card } = ask(&serving(true), Request::StartUpdate).await else {
        panic!("no card");
    };
    let phone_serves = serving(false);
    let decide = Request::Decide {
        card,
        approve: true,
    };
    for request in [decide, Request::StartUpdate] {
        let reply = ask(&phone_serves, request).await;
        assert!(matches!(reply, Response::Error { .. }), "{reply:?}");
    }
    assert_eq!(phone.update.runs(), 0);
    let Response::Status(report) = ask(&phone_serves, Request::Status).await else {
        panic!("no status");
    };
    assert_eq!(report.may_use, Some(false));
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
    let bad_op = br#"{"protocol":{"major":2,"minor":0},"body":{"type":"syncPush","ops":[{"id":"00000000-0000-0000-0000-000000000001","ts":{"wall":1,"counter":0,"device":"zz"},"kind":"project","entity":"00000000-0000-0000-0000-000000000002","field":"name","value":"x"}]}}"#;
    assert!(matches!(
        send(bad_op.to_vec()).await,
        Response::Error { .. }
    ));
}

/// Attack: a device on the version before approvals, which would trust any
/// entry of the list. It gets the version and nothing else, whatever it
/// asks, and this device sends it nothing but its own version.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_on_the_old_version_gets_no_data_either_way() {
    let net = MemoryNetwork::new();
    let (server, rx) = node(&net, 1);
    serve(&server, rx);
    let (old, mut old_rx) = node(&net, 2);
    pair(&old, &server).await;
    server
        .store
        .write(|ctx| ctx.create_project("Secret plans").map(drop))
        .await
        .unwrap();
    let before = ProtocolVersion { major: 1, minor: 6 };
    for body in [
        Request::SyncPull { vector: vec![] },
        Request::SyncPush { ops: vec![] },
        Request::Status,
        Request::StartUpdate,
        Request::App {
            body: serde_json::json!({}),
        },
    ] {
        let envelope = Envelope {
            protocol: before,
            body,
        };
        let reply = old
            .mesh
            .request(
                server.mesh.local_id(),
                serde_json::to_vec(&envelope).unwrap(),
                DEADLINE,
            )
            .await
            .unwrap();
        let reply: Envelope<Response> = serde_json::from_slice(&reply).unwrap();
        assert_eq!(reply.body, Response::UpdateNeeded { protocol: PROTOCOL });
    }

    // The other way: it answers the hello as 1.6 did and notes the rest.
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Some(msg) = old_rx.recv().await {
            let request: Envelope<Request> = serde_json::from_slice(&msg.body).unwrap();
            log.lock().unwrap().push(request.body);
            let reply = Envelope {
                protocol: before,
                // Lies about it: only the version counts.
                body: Response::Hello {
                    app_version: "0.9.0".into(),
                    compatibility: Compatibility::Same,
                },
            };
            msg.reply(serde_json::to_vec(&reply).unwrap());
        }
    });
    let to_old = client(&server, &old);
    let needed =
        |e: ProtocolError| assert!(matches!(e, ProtocolError::UpdateNeeded(v) if v == before));
    needed(to_old.sync(&server.store).await.unwrap_err());
    needed(to_old.status().await.unwrap_err());
    needed(
        to_old
            .app(serde_json::json!({"secret": true}))
            .await
            .unwrap_err(),
    );
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3);
    assert!(
        seen.iter().all(|r| matches!(r, Request::Hello { .. })),
        "{seen:?}"
    );
}

/// A device this one doesn't accept gets an answer to the hello only, even
/// if the mesh lets it connect.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_waits_gets_nothing_but_the_version() {
    let net = MemoryNetwork::new();
    let (server, rx) = node(&net, 1);
    serve(&server, rx);
    let (new, _rx) = node(&net, 2);
    server.mesh.trust().hold_pairings();
    new.mesh.pair(&server.mesh.open_pairing()).await.unwrap();
    assert!(server.mesh.trust().pinned().is_empty());
    let to_server = client(&new, &server);
    to_server.hello("1.0.0").await.unwrap();
    let refused = |e: ProtocolError| assert!(matches!(e, ProtocolError::NotAccepted), "{e}");
    refused(to_server.sync(&new.store).await.unwrap_err());
    refused(to_server.status().await.unwrap_err());
    refused(to_server.start_update().await.unwrap_err());
    refused(to_server.decide(uuid::Uuid::nil(), true).await.unwrap_err());
    refused(to_server.app(serde_json::json!({})).await.unwrap_err());
    assert!(server.store.read(approvals::pending).unwrap().is_empty());
    assert_eq!(server.update.runs(), 0);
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

#[test]
fn a_report_without_models_still_reads_and_none_go_out_empty() {
    // A 1.6 peer's tool entry has no `models`.
    let old = r#"{"name":"claude","found":true,"install":null,"docs":"d"}"#;
    let tool: aitvaras_peer::ToolProbe = serde_json::from_str(old).unwrap();
    assert!(tool.models.is_empty());
    assert!(!serde_json::to_string(&tool).unwrap().contains("models"));
    let listed = r#"{"name":"claude","found":true,"install":null,"docs":"d",
        "models":[{"id":"m-1","efforts":["low"],"defaultEffort":"low","default":true}]}"#;
    let tool: aitvaras_peer::ToolProbe = serde_json::from_str(listed).unwrap();
    assert_eq!(tool.models[0].id, "m-1");
    assert_eq!(tool.models[0].default_effort.as_deref(), Some("low"));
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

/// The greeting's answer comes only after the server restarted: the new
/// connection still needs its own version exchange (#350). After that one,
/// nothing asks again.
#[tokio::test(flavor = "multi_thread")]
async fn a_greeting_answered_after_a_reconnect_doesnt_check_the_new_connection() {
    let net = MemoryNetwork::new();
    let (server, mut rx) = node(&net, 1);
    let (mac, _rx) = node(&net, 2);
    pair(&mac, &server).await;
    let peer = Arc::new(PeerServer::new(
        server.store.clone(),
        server.engine.clone(),
        Arc::new(Host),
    ));
    let greeting = tokio::spawn({
        let client = client(&mac, &server);
        async move { client.hello("1.0.0").await }
    });
    let held = tokio::time::timeout(DEADLINE, rx.recv()).await;
    let held = held.expect("in time").expect("greeting");
    net.restart(server.mesh.local_id());
    // Opens the new connection.
    let to = server.mesh.local_id();
    mac.mesh.send(to, vec![], DEADLINE).await.expect("send");
    assert!(!rx.recv().await.expect("message").is_request());

    let reply = peer.handle(held.from, &held.body).await;
    held.reply(reply);
    greeting.await.expect("join").expect("hello");

    let hellos = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    tokio::spawn({
        let hellos = hellos.clone();
        async move {
            while let Some(msg) = rx.recv().await {
                let sent: Envelope<Request> = serde_json::from_slice(&msg.body).expect("request");
                if matches!(sent.body, Request::Hello { .. }) {
                    hellos.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                let reply = peer.handle(msg.from, &msg.body).await;
                msg.reply(reply);
            }
        }
    });
    for _ in 0..3 {
        client(&mac, &server).status().await.expect("status");
        assert_eq!(hellos.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}

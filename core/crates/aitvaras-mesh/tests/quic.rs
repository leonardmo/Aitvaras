//! The real mesh over UDP on loopback: pairing, messaging and the attacks
//! from the #108 attack pass. Every attack here is a regression test.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_mesh::{
    CONNECT_TIMEOUT, DeviceId, DeviceIdentity, Incoming, MAX_MESSAGE_BYTES, Mesh, MeshError, Pace,
    PairingError, PairingLink, QuicConfig, QuicMesh, TrustStore,
};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;

const DEADLINE: Duration = Duration::from_secs(5);

fn loopback() -> SocketAddr {
    ([127, 0, 0, 1], 0).into()
}

async fn listener() -> (QuicMesh, mpsc::Receiver<Incoming>) {
    let id = DeviceIdentity::generate().expect("identity");
    QuicMesh::start(id, TrustStore::new(), QuicConfig::listener(loopback()))
        .await
        .expect("start listener")
}

async fn phone() -> (QuicMesh, mpsc::Receiver<Incoming>) {
    let id = DeviceIdentity::generate().expect("identity");
    QuicMesh::start(id, TrustStore::new(), QuicConfig::outgoing_only(loopback()))
        .await
        .expect("start phone")
}

fn link_for(mesh: &QuicMesh) -> PairingLink {
    mesh.open_pairing(vec![mesh.local_addr().expect("addr")])
}

/// Answers every request with "echo:" + body and counts every message.
type Seen = Arc<Mutex<Vec<(DeviceId, Vec<u8>)>>>;

fn echo(mut rx: mpsc::Receiver<Incoming>) -> Seen {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if let Ok(mut log) = log.lock() {
                log.push((msg.from, msg.body.clone()));
            }
            let mut reply = b"echo:".to_vec();
            reply.extend_from_slice(&msg.body);
            msg.reply(reply);
        }
    });
    seen
}

fn count(seen: &Seen) -> usize {
    seen.lock().map(|s| s.len()).unwrap_or(usize::MAX)
}

#[tokio::test]
async fn pair_and_exchange_both_ways_over_one_outgoing_connection() {
    let (server, rx_s) = listener().await;
    let (phone, rx_p) = phone().await;
    let seen_s = echo(rx_s);
    let seen_p = echo(rx_p);

    phone.pair(&link_for(&server)).await.expect("pair");
    assert!(server.trust().is_pinned(&phone.local_id()));
    assert!(phone.trust().is_pinned(&server.local_id()));

    let reply = phone
        .request(server.local_id(), b"hi".to_vec(), DEADLINE)
        .await;
    assert_eq!(reply.expect("phone->server"), b"echo:hi");
    // The phone doesn't listen: the server reaches it over the phone's
    // own connection.
    let reply = server
        .request(phone.local_id(), b"yo".to_vec(), DEADLINE)
        .await;
    assert_eq!(reply.expect("server->phone"), b"echo:yo");
    phone
        .send(server.local_id(), b"note".to_vec(), DEADLINE)
        .await
        .expect("one-way");

    // Senders are the authenticated keys.
    let s = seen_s.lock().expect("lock").clone();
    assert!(s.iter().all(|(from, _)| *from == phone.local_id()));
    assert_eq!(s.len(), 2);
    assert_eq!(count(&seen_p), 1);
    assert_eq!(phone.stats().connect_attempts, 1, "one connection reused");
    server.close().await;
    phone.close().await;
}

#[tokio::test]
async fn wrong_secret_then_right_secret() {
    let (server, _rx) = listener().await;
    let (phone, _rx_p) = phone().await;
    let link = link_for(&server);

    let err = phone.pair(&link.with_random_secret()).await;
    assert_eq!(err, Err(MeshError::Pairing(PairingError::WrongSecret)));
    assert!(!server.trust().is_pinned(&phone.local_id()));
    assert!(!phone.trust().is_pinned(&server.local_id()));
    assert_eq!(server.stats().pairing_failures, 1);

    // A few failures don't close the window for the real device.
    phone.pair(&link).await.expect("pair with the right secret");
    server.close().await;
}

#[tokio::test]
async fn closed_window_and_reused_link_are_refused() {
    let (server, _rx) = listener().await;
    let (a, _ra) = phone().await;
    let (b, _rb) = phone().await;
    let link = link_for(&server);
    a.pair(&link).await.expect("pair");

    // Single use: replaying the link from the QR code later gets nowhere,
    // not even through the handshake.
    let err = b.pair(&link).await;
    assert_eq!(err, Err(MeshError::Pairing(PairingError::WindowClosed)));

    let link = link_for(&server);
    server.close_pairing();
    let err = b.pair(&link).await;
    assert_eq!(err, Err(MeshError::Pairing(PairingError::WindowClosed)));
    assert!(!server.trust().is_pinned(&b.local_id()));
    server.close().await;
}

#[tokio::test]
async fn unpinned_device_gets_no_answer_beyond_the_handshake() {
    let (server, rx) = listener().await;
    let seen = echo(rx);
    let (stranger, _r) = phone().await;
    // The stranger knows the server's fingerprint and address, and pins it.
    stranger.trust().pin(server.local_id());
    stranger.set_peer_addrs(server.local_id(), vec![server.local_addr().expect("addr")]);

    let err = stranger
        .request(server.local_id(), b"x".to_vec(), DEADLINE)
        .await;
    assert_eq!(err, Err(MeshError::NotPaired(server.local_id())));
    assert_eq!(count(&seen), 0);
    assert_eq!(server.stats().connections, 0);
    assert!(server.stats().handshakes_failed >= 1);
    server.close().await;
}

#[tokio::test]
async fn substituted_key_is_rejected_after_pairing_and_during_pairing() {
    let (server, _rx) = listener().await;
    let (phone, _rp) = phone().await;
    let (attacker, _ra) = listener().await;
    let attacker_addr = attacker.local_addr().expect("addr");

    // MITM during pairing: the attacker sits at the address from the QR
    // code. The phone expects the fingerprint from the QR code.
    let attacker_link = attacker.open_pairing(vec![attacker_addr]);
    let mut link = link_for(&server);
    link.addrs = vec![attacker_addr];
    let err = phone.pair(&link).await;
    assert_eq!(err, Err(MeshError::Authentication(server.local_id())));
    assert!(!phone.trust().is_pinned(&attacker.local_id()));
    drop(attacker_link);

    // After pairing: the attacker takes over the server's address.
    let mut link = link_for(&server);
    phone.pair(&link).await.expect("pair");
    link.addrs = vec![attacker_addr];
    phone.close().await;
    let (phone2, _r2) = {
        // A fresh endpoint with the same pins, so nothing is cached.
        let id = DeviceIdentity::generate().expect("id");
        QuicMesh::start(id, TrustStore::new(), QuicConfig::outgoing_only(loopback()))
            .await
            .expect("start")
    };
    phone2.trust().pin(server.local_id());
    phone2.set_peer_addrs(server.local_id(), link.addrs.clone());
    let err = phone2.request(server.local_id(), vec![], DEADLINE).await;
    assert_eq!(err, Err(MeshError::Authentication(server.local_id())));
    assert_eq!(attacker.stats().connections, 0);
    server.close().await;
    attacker.close().await;
}

#[tokio::test]
async fn offline_peer_fails_within_the_connect_timeout_then_at_once() {
    let (server, _rx) = listener().await;
    let (phone, _rp) = phone().await;
    phone.pair(&link_for(&server)).await.expect("pair");
    let server_id = server.local_id();
    server.close().await;
    drop(server);
    phone.close().await;

    // A fresh phone with the pin but no live connection.
    let (phone, _rp) = self::phone().await;
    phone.trust().pin(server_id);
    // Nothing listens here (TEST-NET address: packets go nowhere).
    phone.set_peer_addrs(server_id, vec!["192.0.2.1:9".parse().expect("addr")]);

    let started = tokio::time::Instant::now();
    let err = phone
        .request(server_id, vec![], Duration::from_secs(30))
        .await;
    assert_eq!(err, Err(MeshError::Offline(server_id)));
    assert!(started.elapsed() < CONNECT_TIMEOUT + Duration::from_secs(1));
    let attempts = phone.stats().connect_attempts;

    // In the back-off: no new connection attempt at all.
    let err = phone
        .request(server_id, vec![], Duration::from_secs(30))
        .await;
    assert_eq!(err, Err(MeshError::Offline(server_id)));
    assert_eq!(phone.stats().connect_attempts, attempts);

    // A deadline shorter than the connect timeout wins.
    let other = DeviceIdentity::generate().expect("id").id();
    phone.trust().pin(other);
    phone.set_peer_addrs(other, vec!["192.0.2.2:9".parse().expect("addr")]);
    let err = phone
        .request(other, vec![], Duration::from_millis(200))
        .await;
    assert_eq!(err, Err(MeshError::Timeout));
}

#[tokio::test]
async fn garbage_frames_are_reset_and_the_connection_survives() {
    let (server, rx) = listener().await;
    let seen = echo(rx);
    let (phone, _rp) = phone().await;
    phone.pair(&link_for(&server)).await.expect("pair");
    let to = server.local_id();

    assert!(
        phone.send_raw_frame(to, vec![]).await.is_err(),
        "empty frame"
    );
    assert!(
        phone.send_raw_frame(to, vec![9, 1, 2]).await.is_err(),
        "unknown kind"
    );
    assert!(
        phone.send_raw_frame(to, vec![2; 33]).await.is_err(),
        "pairing frame on a mesh connection"
    );
    let mut big = vec![0u8; MAX_MESSAGE_BYTES + 2];
    big[0] = 0;
    assert!(phone.send_raw_frame(to, big).await.is_err(), "oversized");

    assert_eq!(server.stats().frames_rejected, 4);
    assert_eq!(count(&seen), 0, "no garbage reached the app");
    let reply = phone.request(to, b"ok".to_vec(), DEADLINE).await;
    assert_eq!(reply.expect("still works"), b"echo:ok");
    server.close().await;
}

#[tokio::test]
async fn revoked_device_is_cut_off() {
    let (server, rx) = listener().await;
    let seen = echo(rx);
    let (phone, _rp) = phone().await;
    phone.pair(&link_for(&server)).await.expect("pair");
    phone
        .request(server.local_id(), vec![], DEADLINE)
        .await
        .expect("paired");

    server.revoke(&phone.local_id());
    assert!(!server.trust().is_pinned(&phone.local_id()));
    // The open connection is closed and a reconnect fails in the handshake.
    let err = phone
        .request(server.local_id(), b"after".to_vec(), DEADLINE)
        .await;
    assert!(err.is_err(), "revoked device was served");
    let err = phone
        .request(server.local_id(), b"after".to_vec(), DEADLINE)
        .await;
    assert!(err.is_err(), "revoked device was served");
    assert_eq!(count(&seen), 1);
    server.close().await;
}

type Capture = Arc<Mutex<Vec<Vec<u8>>>>;

#[tokio::test]
async fn pin_removed_from_the_trust_store_cuts_off_an_open_connection() {
    // Later, revocations arrive as synced pairing data and change the trust
    // store directly, without `QuicMesh::revoke`.
    let (server, rx) = listener().await;
    let seen = echo(rx);
    let (phone, _rp) = phone().await;
    phone.pair(&link_for(&server)).await.expect("pair");
    phone
        .request(server.local_id(), b"before".to_vec(), DEADLINE)
        .await
        .expect("paired");

    server.trust().revoke(&phone.local_id());
    let err = phone
        .request(server.local_id(), b"after".to_vec(), DEADLINE)
        .await;
    assert!(
        err.is_err(),
        "served over the open connection after unpinning"
    );
    assert_eq!(count(&seen), 1);
    // And the server no longer sends to it either.
    let err = server.request(phone.local_id(), vec![], DEADLINE).await;
    assert_eq!(err, Err(MeshError::NotTrusted(phone.local_id())));
    server.close().await;
}

#[tokio::test]
async fn re_pairing_works_when_the_listener_still_pins_the_joiner() {
    let (server, rx) = listener().await;
    let seen = echo(rx);
    let (phone, _rp) = phone().await;
    phone.pair(&link_for(&server)).await.expect("pair");

    // The phone removes the server on its side only, then scans a new code.
    phone.revoke(&server.local_id());
    assert!(server.trust().is_pinned(&phone.local_id()));
    phone.pair(&link_for(&server)).await.expect("re-pair");
    let reply = phone
        .request(server.local_id(), b"back".to_vec(), DEADLINE)
        .await;
    assert_eq!(reply.expect("works again"), b"echo:back");
    assert_eq!(count(&seen), 1);

    // A wrong secret on that path is still refused.
    phone.revoke(&server.local_id());
    let err = phone.pair(&link_for(&server).with_random_secret()).await;
    assert!(err.is_err(), "re-pair with a wrong secret succeeded");
    assert!(!phone.trust().is_pinned(&server.local_id()));
    server.close().await;
}

#[tokio::test]
async fn parallel_calls_share_one_new_connection() {
    let (server, rx) = listener().await;
    let _seen = echo(rx);
    let (phone, _rp) = phone().await;
    phone.pair(&link_for(&server)).await.expect("pair");
    // Drop the phone's connection, keep both pins.
    phone.revoke(&server.local_id());
    phone.trust().pin(server.local_id());
    phone.set_peer_addrs(server.local_id(), vec![server.local_addr().expect("addr")]);
    let attempts = phone.stats().connect_attempts;
    let connections = server.stats().connections;

    let calls: Vec<_> = (0..8)
        .map(|i| {
            let phone = phone.clone();
            let to = server.local_id();
            tokio::spawn(async move { phone.request(to, vec![i], DEADLINE).await })
        })
        .collect();
    for call in calls {
        call.await.expect("join").expect("request");
    }
    assert_eq!(phone.stats().connect_attempts, attempts + 1);
    assert_eq!(server.stats().connections, connections + 1);
    server.close().await;
}

#[tokio::test]
async fn restarted_device_replaces_its_old_connection() {
    // The phone app is killed without a close and relaunched with the same
    // stored identity: the server must switch to the new connection, not
    // keep the old one that still looks alive.
    let store = aitvaras_mesh::MemorySecretStore::new();
    let (server, rx) = listener().await;
    let _seen = echo(rx);
    let start_phone = || async {
        let id = DeviceIdentity::load_or_create(&store).expect("identity");
        QuicMesh::start(id, TrustStore::new(), QuicConfig::outgoing_only(loopback()))
            .await
            .expect("start")
    };
    let (old, old_rx) = start_phone().await;
    old.pair(&link_for(&server)).await.expect("pair");
    drop(old_rx); // the old app no longer answers anything

    let (new, new_rx) = start_phone().await;
    let seen_new = echo(new_rx);
    new.trust().pin(server.local_id());
    new.set_peer_addrs(server.local_id(), vec![server.local_addr().expect("addr")]);
    new.request(server.local_id(), b"hi".to_vec(), DEADLINE)
        .await
        .expect("new connection works");

    let reply = server
        .request(new.local_id(), b"to-phone".to_vec(), DEADLINE)
        .await;
    assert_eq!(
        reply.expect("server reaches the relaunched phone"),
        b"echo:to-phone"
    );
    assert_eq!(count(&seen_new), 1);
    server.close().await;
}

/// A device that was killed without a goodbye dials back in while the other
/// one still holds the connection it had opened to it before. That one is
/// dead, so the new one counts, whichever of the two has the smaller id.
#[tokio::test]
async fn a_restarted_device_is_reached_though_the_other_opened_the_dead_connection() {
    for survivor_smaller in [true, false] {
        let store = aitvaras_mesh::MemorySecretStore::new();
        let restarting = DeviceIdentity::load_or_create(&store).expect("identity");
        let id = restarting.id();
        let mine = loop {
            let mine = DeviceIdentity::generate().expect("identity");
            if (mine.id() < id) == survivor_smaller {
                break mine;
            }
        };
        let (survivor, rx) =
            QuicMesh::start(mine, TrustStore::new(), QuicConfig::listener(loopback()))
                .await
                .expect("start");
        let _seen = echo(rx);

        // A runtime of its own, so it ends like a killed process.
        let old = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("runtime");
        let link = old
            .spawn(async move {
                let (mesh, rx) = QuicMesh::start(
                    restarting,
                    TrustStore::new(),
                    QuicConfig::listener(loopback()),
                )
                .await
                .expect("start");
                echo(rx);
                let link = link_for(&mesh);
                tokio::spawn(async move {
                    let _alive = mesh;
                    std::future::pending::<()>().await;
                });
                link
            })
            .await
            .expect("old");
        survivor.pair(&link).await.expect("pair");
        survivor
            .request(id, b"before".to_vec(), DEADLINE)
            .await
            .expect("before");
        old.shutdown_background();

        let again = DeviceIdentity::load_or_create(&store).expect("identity");
        let (back, back_rx) =
            QuicMesh::start(again, TrustStore::new(), QuicConfig::listener(loopback()))
                .await
                .expect("start");
        let _seen = echo(back_rx);
        back.trust().pin(survivor.local_id());
        back.set_peer_addrs(
            survivor.local_id(),
            vec![survivor.local_addr().expect("addr")],
        );
        back.request(survivor.local_id(), b"back".to_vec(), DEADLINE)
            .await
            .expect("it reaches the other one");
        // Now, and after the time a duplicate gets.
        for wait in [Duration::ZERO, Duration::from_millis(2500)] {
            tokio::time::sleep(wait).await;
            let reply = survivor.request(id, b"news".to_vec(), DEADLINE).await;
            assert_eq!(
                reply,
                Ok(b"echo:news".to_vec()),
                "smaller id: {survivor_smaller}, after {wait:?}"
            );
        }
        survivor.close().await;
        back.close().await;
    }
}

/// Answers every request with `name`, to tell which end answered: "slow"
/// after a while, "never" not at all.
fn say(name: &'static str, mut rx: mpsc::Receiver<Incoming>) {
    tokio::spawn(async move {
        let mut kept = Vec::new();
        while let Some(msg) = rx.recv().await {
            match msg.body.as_slice() {
                b"never" => kept.push(msg),
                b"slow" => {
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        msg.reply(name.into());
                    });
                }
                _ => msg.reply(name.into()),
            }
        }
    });
}

/// A relay to `target` that drops everything while its switch is off and
/// takes `delay` each way.
async fn switched_relay(target: SocketAddr, delay: Duration) -> (SocketAddr, Arc<AtomicBool>) {
    let sock = Arc::new(UdpSocket::bind(loopback()).await.expect("relay"));
    let addr = sock.local_addr().expect("addr");
    let on = Arc::new(AtomicBool::new(true));
    let passes = on.clone();
    tokio::spawn(async move {
        let mut client = None;
        let mut buf = vec![0u8; 65_536];
        while let Ok((n, from)) = sock.recv_from(&mut buf).await {
            if from != target {
                client = Some(from);
            }
            let to = if from == target { client } else { Some(target) };
            if let (true, Some(to)) = (passes.load(Ordering::SeqCst), to) {
                let (sock, data) = (sock.clone(), buf[..n].to_vec());
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = sock.send_to(&data, to).await;
                });
            }
        }
    });
    (addr, on)
}

/// A relay to `target` that passes on at most `rate` bytes per second of
/// what the target sends, and drops what it can't hold.
async fn slow_relay(target: SocketAddr, rate: u32) -> SocketAddr {
    let sock = Arc::new(UdpSocket::bind(loopback()).await.expect("relay"));
    let addr = sock.local_addr().expect("addr");
    let (queue, mut queued) = mpsc::channel::<(Vec<u8>, SocketAddr)>(64);
    let out = sock.clone();
    tokio::spawn(async move {
        while let Some((data, to)) = queued.recv().await {
            let size = u32::try_from(data.len()).expect("a packet");
            let _ = out.send_to(&data, to).await;
            tokio::time::sleep(Duration::from_secs(1) * size / rate).await;
        }
    });
    tokio::spawn(async move {
        let mut client = None;
        let mut buf = vec![0u8; 65_536];
        while let Ok((n, from)) = sock.recv_from(&mut buf).await {
            if from != target {
                client = Some(from);
                let _ = sock.send_to(&buf[..n], target).await;
            } else if let Some(to) = client {
                let _ = queue.try_send((buf[..n].to_vec(), to));
            }
        }
    });
    addr
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A device in doubt: `me` (the smaller id) opened a connection to it that
/// is silent for now, and the device came in with a new one.
struct Doubt {
    me: QuicMesh,
    seen: Seen,
    device: DeviceId,
    /// The device's two ends: the silent connection's and the new one's.
    old: QuicMesh,
    new: QuicMesh,
    /// Lets the silent one through again.
    heard: Arc<AtomicBool>,
    store: aitvaras_mesh::MemorySecretStore,
}

/// `busy` requests stay open on the first connection.
async fn doubt(busy: usize) -> Doubt {
    let store = aitvaras_mesh::MemorySecretStore::new();
    let load = || DeviceIdentity::load_or_create(&store).expect("identity");
    let device = load().id();
    let mine = loop {
        let mine = DeviceIdentity::generate().expect("identity");
        if mine.id() < device {
            break mine;
        }
    };
    let start = |id| QuicMesh::start(id, TrustStore::new(), QuicConfig::listener(loopback()));
    let (me, rx) = start(mine).await.expect("start");
    let seen = echo(rx);
    let (old, rx) = start(load()).await.expect("start");
    say("old", rx);
    let (relay, heard) = switched_relay(old.local_addr().expect("addr"), Duration::ZERO).await;
    me.pair(&old.open_pairing(vec![relay])).await.expect("pair");
    assert_eq!(ask(&me, device).await, Ok(b"old".to_vec()));
    for _ in 0..busy {
        let me = me.clone();
        let wait = Duration::from_secs(60);
        tokio::spawn(async move { me.request(device, b"never".to_vec(), wait).await });
    }
    // They are on their way before the relay goes silent.
    tokio::time::sleep(Duration::from_millis(200)).await;

    heard.store(false, Ordering::SeqCst);
    let (new, rx) = start(load()).await.expect("start");
    say("new", rx);
    new.trust().pin(me.local_id());
    new.set_peer_addrs(me.local_id(), vec![me.local_addr().expect("addr")]);
    ask(&new, me.local_id()).await.expect("it comes in");
    assert_eq!(ask(&me, device).await, Ok(b"new".to_vec()));
    Doubt {
        me,
        seen,
        device,
        old,
        new,
        heard,
        store,
    }
}

impl Doubt {
    async fn close(&self) {
        for mesh in [&self.me, &self.old, &self.new] {
            mesh.close().await;
        }
    }
}

async fn ask(mesh: &QuicMesh, to: DeviceId) -> Result<Vec<u8>, MeshError> {
    mesh.request(to, b"who".to_vec(), DEADLINE).await
}

#[tokio::test]
async fn a_connection_that_answers_again_is_kept_and_the_new_one_ends() {
    let d = doubt(0).await;
    let asked = count(&d.seen);
    d.heard.store(true, Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(10), async {
        while ask(&d.me, d.device).await != Ok(b"old".to_vec()) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("back on the old one");
    until("one left", || d.me.open_connections() == 1).await;
    assert_eq!(ask(&d.me, d.device).await, Ok(b"old".to_vec()));
    assert_eq!(
        count(&d.seen),
        asked,
        "asking whether it's there is no request"
    );
    d.close().await;
}

/// The device keeps the older connection up, but it's so full that no
/// answer comes: it ends all the same, so these can't pile up.
#[tokio::test]
async fn a_connection_that_stays_up_without_an_answer_ends() {
    let d = doubt(32).await;
    d.heard.store(true, Ordering::SeqCst);
    until("one left", || d.me.open_connections() == 1).await;
    assert_eq!(ask(&d.me, d.device).await, Ok(b"new".to_vec()));
    d.close().await;
}

/// Revoked while its older connection is in doubt: the answer that comes
/// later brings nothing back, not even once it's paired again.
#[tokio::test]
async fn a_device_revoked_while_in_doubt_stays_out() {
    let d = doubt(0).await;
    d.me.revoke(&d.device);
    let asked = count(&d.seen);
    d.heard.store(true, Ordering::SeqCst);
    assert_eq!(
        ask(&d.me, d.device).await,
        Err(MeshError::NotTrusted(d.device))
    );
    assert!(ask(&d.new, d.me.local_id()).await.is_err());
    until("all ended", || d.me.open_connections() == 0).await;
    assert_eq!(count(&d.seen), asked);

    d.me.set_peer_addrs(d.device, Vec::new());
    d.me.trust().pin(d.device);
    assert!(ask(&d.me, d.device).await.is_err(), "nothing was kept");
    d.close().await;
}

/// Cutting a device off, or getting a new key, ends all its connections at
/// once: nothing it asked before on the one in doubt is still answered.
#[tokio::test]
async fn cutting_a_device_off_ends_the_connection_in_doubt_too() {
    type Cut = fn(&QuicMesh, &DeviceId);
    let cuts: [Cut; 4] = [
        |me, id| me.revoke(id),
        |me, id| me.remove(id),
        |me, id| me.dismiss(id, "Test"),
        |me, _| {
            me.replace_identity(DeviceIdentity::generate().expect("identity"))
                .expect("new key");
        },
    ];
    for cut in cuts {
        // So full that it can't answer, and would only end after 15 s.
        let d = doubt(32).await;
        d.heard.store(true, Ordering::SeqCst);
        cut(&d.me, &d.device);
        tokio::time::timeout(
            Duration::from_secs(5),
            until("all ended", || d.me.open_connections() == 0),
        )
        .await
        .expect("at once");
        d.close().await;
    }
}

/// The device comes in twice while its first connection is in doubt: when
/// that one answers, the newest stays.
#[tokio::test]
async fn a_second_new_connection_is_not_replaced_by_the_oldest() {
    let d = doubt(0).await;
    let id = DeviceIdentity::load_or_create(&d.store).expect("identity");
    let (third, rx) = QuicMesh::start(id, TrustStore::new(), QuicConfig::listener(loopback()))
        .await
        .expect("start");
    say("third", rx);
    third.trust().pin(d.me.local_id());
    third.set_peer_addrs(d.me.local_id(), vec![d.me.local_addr().expect("addr")]);
    ask(&third, d.me.local_id()).await.expect("it comes in");
    d.heard.store(true, Ordering::SeqCst);
    until("one left", || d.me.open_connections() == 1).await;
    assert_eq!(ask(&d.me, d.device).await, Ok(b"third".to_vec()));
    third.close().await;
    d.close().await;
}

/// Keys that aren't paired (never, or no longer) dial again and again, with
/// a pairing window open and without: the paired device's connection is the
/// same one all along and answers.
#[tokio::test]
async fn keys_that_arent_paired_cant_replace_or_stall_a_connection() {
    let (me, rx) = listener().await;
    let _seen = echo(rx);
    let (paired, rx) = listener().await;
    say("paired", rx);
    me.pair(&link_for(&paired)).await.expect("pair");
    let (revoked, _rx) = phone().await;
    revoked.pair(&link_for(&me)).await.expect("pair");
    me.revoke(&revoked.local_id());
    let (stranger, _rx) = phone().await;
    let before = me.stats().connections;
    let at = me.local_addr().expect("addr");
    for open in [false, true] {
        if open {
            me.open_pairing(vec![at]);
        } else {
            me.close_pairing();
        }
        for mesh in [&revoked, &stranger] {
            for _ in 0..3 {
                mesh.trust().pin(me.local_id());
                // Clears "offline", so each one dials.
                mesh.set_peer_addrs(me.local_id(), vec![at]);
                assert!(ask(mesh, me.local_id()).await.is_err());
                let reply = me
                    .request(paired.local_id(), vec![1], Duration::from_secs(1))
                    .await;
                assert_eq!(reply, Ok(b"paired".to_vec()));
            }
        }
    }
    assert_eq!(me.stats().connections, before, "none of theirs counted");
    for mesh in [&me, &paired] {
        mesh.close().await;
    }
}

/// A paired device that connects over and over only replaces its own
/// connection.
#[tokio::test]
async fn a_paired_device_cant_displace_another_ones_connection() {
    let (me, rx) = listener().await;
    let _seen = echo(rx);
    let (quiet, rx) = listener().await;
    say("quiet", rx);
    me.pair(&link_for(&quiet)).await.expect("pair");
    let store = aitvaras_mesh::MemorySecretStore::new();
    let mut busy = Vec::new();
    for _ in 0..5 {
        let id = DeviceIdentity::load_or_create(&store).expect("identity");
        let (mesh, rx) = QuicMesh::start(id, TrustStore::new(), QuicConfig::listener(loopback()))
            .await
            .expect("start");
        say("busy", rx);
        mesh.pair(&link_for(&me)).await.expect("pair");
        assert_eq!(ask(&me, mesh.local_id()).await, Ok(b"busy".to_vec()));
        assert_eq!(ask(&me, quiet.local_id()).await, Ok(b"quiet".to_vec()));
        busy.push(mesh);
    }
    until("one each", || me.open_connections() == 2).await;
    assert_eq!(ask(&me, quiet.local_id()).await, Ok(b"quiet".to_vec()));
    assert_eq!(quiet.stats().connections, 1);
    for mesh in busy.iter().chain([&me, &quiet]) {
        mesh.close().await;
    }
}

/// The other one connects in while this one dials it: that connection is
/// new, so the rule applies at once and the request isn't cut off with the
/// duplicate.
#[tokio::test]
async fn a_request_that_dialed_goes_on_the_connection_that_stays() {
    let (a, b) = (listener().await, listener().await);
    let ((small, small_rx), (big, _rx)) = if a.0.local_id() < b.0.local_id() {
        (a, b)
    } else {
        (b, a)
    };
    say("small", small_rx);
    let (relay, on) = switched_relay(small.local_addr().expect("addr"), Duration::ZERO).await;
    on.store(false, Ordering::SeqCst);
    big.trust().pin(small.local_id());
    big.set_peer_addrs(small.local_id(), vec![relay]);
    let slow = tokio::spawn({
        let (big, to) = (big.clone(), small.local_id());
        async move { big.request(to, b"slow".to_vec(), 2 * DEADLINE).await }
    });
    until("it dials", || big.stats().connect_attempts == 1).await;
    small.trust().pin(big.local_id());
    small.set_peer_addrs(big.local_id(), vec![big.local_addr().expect("addr")]);
    let _none = small
        .request(big.local_id(), Vec::new(), Duration::from_millis(500))
        .await;
    assert_eq!(big.stats().connections, 1, "it came in first");
    on.store(true, Ordering::SeqCst);
    let reply = slow.await.expect("join");
    assert_eq!(big.stats().connections, 2, "and the dial got through");
    assert_eq!(reply, Ok(b"small".to_vec()));
    for mesh in [&small, &big] {
        mesh.close().await;
    }
}

/// Both dialed at once, and the smaller id's connection was there first: a
/// request it starts before it heard back goes on that one too, not on the
/// one the other device is about to close.
#[tokio::test]
async fn a_request_right_after_both_dialed_is_not_cut_off() {
    let (a, b) = (listener().await, listener().await);
    let ((small, _rx), (big, big_rx)) = if a.0.local_id() < b.0.local_id() {
        (a, b)
    } else {
        (b, a)
    };
    say("big", big_rx);
    let far = Duration::from_millis(100);
    let (to_big, _on) = switched_relay(big.local_addr().expect("addr"), far).await;
    let (to_small, on) = switched_relay(small.local_addr().expect("addr"), Duration::ZERO).await;
    on.store(false, Ordering::SeqCst);
    for (one, other, at) in [(&small, &big, to_big), (&big, &small, to_small)] {
        one.trust().pin(other.local_id());
        one.set_peer_addrs(other.local_id(), vec![at]);
    }
    let dials = tokio::spawn({
        let (big, to) = (big.clone(), small.local_id());
        async move { big.send(to, Vec::new(), DEADLINE).await }
    });
    until("it dials", || big.stats().connect_attempts == 1).await;
    ask(&small, big.local_id()).await.expect("its own is there");
    on.store(true, Ordering::SeqCst);
    until("both are", || small.stats().connections == 2).await;
    let reply = small
        .request(big.local_id(), b"slow".to_vec(), 2 * DEADLINE)
        .await;
    assert_eq!(reply, Ok(b"big".to_vec()));
    let _ = dials.await;
    for mesh in [&small, &big] {
        mesh.close().await;
    }
}

/// Both dialed at once, and the bigger id's dial got through first, so its
/// first request is on the connection that loses. Returns both devices, the
/// smaller id first, once both connections are up, and that request.
async fn on_the_loser(
    body: &'static [u8],
) -> (
    QuicMesh,
    QuicMesh,
    tokio::task::JoinHandle<Result<Vec<u8>, MeshError>>,
) {
    let (a, b) = (listener().await, listener().await);
    let ((small, small_rx), (big, big_rx)) = if a.0.local_id() < b.0.local_id() {
        (a, b)
    } else {
        (b, a)
    };
    say("small", small_rx);
    say("big", big_rx);
    let (to_big, on) = switched_relay(big.local_addr().expect("addr"), Duration::ZERO).await;
    on.store(false, Ordering::SeqCst);
    let to_small = small.local_addr().expect("addr");
    for (one, other, at) in [(&small, &big, to_big), (&big, &small, to_small)] {
        one.trust().pin(other.local_id());
        one.set_peer_addrs(other.local_id(), vec![at]);
    }
    let dials = tokio::spawn({
        let (small, to) = (small.clone(), big.local_id());
        async move { ask(&small, to).await }
    });
    until("it dials", || small.stats().connect_attempts == 1).await;
    let request = tokio::spawn({
        let (big, to) = (big.clone(), small.local_id());
        async move { big.request(to, body.to_vec(), 4 * DEADLINE).await }
    });
    until("the other is there", || small.stats().connections == 1).await;
    on.store(true, Ordering::SeqCst);
    dials.await.expect("join").expect("the smaller id's dial");
    until("both are", || big.stats().connections == 2).await;
    assert_eq!((small.open_connections(), big.open_connections()), (2, 2));
    (small, big, request)
}

/// The losing connection stays until the request on it is answered (#431),
/// and no longer.
#[tokio::test]
async fn a_slow_request_on_the_connection_that_loses_is_answered() {
    let (small, big, request) = on_the_loser(b"slow").await;
    assert_eq!(request.await.expect("join"), Ok(b"small".to_vec()));
    until("one left", || {
        small.open_connections() == 1 && big.open_connections() == 1
    })
    .await;
    assert_eq!(ask(&big, small.local_id()).await, Ok(b"small".to_vec()));
    assert_eq!(ask(&small, big.local_id()).await, Ok(b"big".to_vec()));
    for mesh in [&small, &big] {
        mesh.close().await;
    }
}

/// The older connection didn't answer for a moment, so a request went out on
/// the new one. When the older one is used again, the new one stays for
/// that request.
#[tokio::test]
async fn an_open_request_survives_going_back_to_the_older_connection() {
    let d = doubt(0).await;
    let open = tokio::spawn({
        let (me, device) = (d.me.clone(), d.device);
        async move { me.request(device, b"never".to_vec(), 12 * DEADLINE).await }
    });
    // It's on its way before the older one is heard again.
    tokio::time::sleep(Duration::from_millis(200)).await;
    d.heard.store(true, Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(10), async {
        while ask(&d.me, d.device).await != Ok(b"old".to_vec()) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("back on the old one");
    // Longer than a connection without a request gets.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!open.is_finished());
    assert_eq!(d.me.open_connections(), 2);
    open.abort();
    until("one left", || d.me.open_connections() == 1).await;
    d.close().await;
}

/// The bigger id gives up the connection it just dialed, since the smaller
/// one's is there. That one went silent, so the smaller id sends its
/// requests on the dialed one: they're answered there.
#[tokio::test]
async fn slow_requests_survive_on_a_dial_that_was_given_up() {
    let (a, b) = (listener().await, listener().await);
    let ((small, _rx), (big, big_rx)) = if a.0.local_id() < b.0.local_id() {
        (a, b)
    } else {
        (b, a)
    };
    say("big", big_rx);
    let relay = |mesh: &QuicMesh| switched_relay(mesh.local_addr().expect("addr"), Duration::ZERO);
    let (to_big, big_on) = relay(&big).await;
    let (to_small, small_on) = relay(&small).await;
    small_on.store(false, Ordering::SeqCst);
    for (one, other, at) in [(&small, &big, to_big), (&big, &small, to_small)] {
        one.trust().pin(other.local_id());
        one.set_peer_addrs(other.local_id(), vec![at]);
    }
    let dials = tokio::spawn({
        let (big, to) = (big.clone(), small.local_id());
        async move { big.send(to, Vec::new(), Duration::from_secs(2)).await }
    });
    until("it dials", || big.stats().connect_attempts == 1).await;
    ask(&small, big.local_id()).await.expect("its own is there");
    big_on.store(false, Ordering::SeqCst);
    small_on.store(true, Ordering::SeqCst);
    until("both are", || small.stats().connections == 2).await;
    // The second one starts right after the first is answered.
    for _ in 0..2 {
        let reply = small
            .request(big.local_id(), b"slow".to_vec(), 4 * DEADLINE)
            .await;
        assert_eq!(reply, Ok(b"big".to_vec()));
    }
    let _ = dials.await;
    for mesh in [&small, &big] {
        mesh.close().await;
    }
}

/// An answer that takes long to arrive counts as open until it's there.
#[tokio::test]
async fn a_large_answer_over_a_slow_link_arrives_on_the_connection_that_loses() {
    const SIZE: usize = 600_000;
    let (a, b) = (listener().await, listener().await);
    let ((small, mut small_rx), (big, big_rx)) = if a.0.local_id() < b.0.local_id() {
        (a, b)
    } else {
        (b, a)
    };
    say("big", big_rx);
    tokio::spawn(async move {
        while let Some(msg) = small_rx.recv().await {
            msg.reply(vec![7; SIZE]);
        }
    });
    let to_small = slow_relay(small.local_addr().expect("addr"), 120_000).await;
    let (to_big, on) = switched_relay(big.local_addr().expect("addr"), Duration::ZERO).await;
    on.store(false, Ordering::SeqCst);
    for (one, other, at) in [(&small, &big, to_big), (&big, &small, to_small)] {
        one.trust().pin(other.local_id());
        one.set_peer_addrs(other.local_id(), vec![at]);
    }
    let dials = tokio::spawn({
        let (small, to) = (small.clone(), big.local_id());
        async move { ask(&small, to).await }
    });
    until("it dials", || small.stats().connect_attempts == 1).await;
    let large = tokio::spawn({
        let (big, to) = (big.clone(), small.local_id());
        async move { big.request(to, Vec::new(), 6 * DEADLINE).await }
    });
    until("the other is there", || small.stats().connections == 1).await;
    on.store(true, Ordering::SeqCst);
    dials.await.expect("join").expect("the smaller id's dial");
    let reply = large.await.expect("join").expect("arrives");
    assert_eq!(reply.len(), SIZE);
    for mesh in [&small, &big] {
        mesh.close().await;
    }
}

/// A request that keeps the losing connection open doesn't keep a revoked
/// device in: the connection ends at once, and nothing comes over it again.
#[tokio::test]
async fn a_revoked_device_loses_the_connection_that_waits_for_its_request() {
    let (small, big, request) = on_the_loser(b"never").await;
    // The time a connection without a request gets.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(small.open_connections(), 2, "the request holds it");
    small.revoke(&big.local_id());
    let reply = tokio::time::timeout(Duration::from_secs(2), request).await;
    let reply = reply.expect("at once").expect("join");
    assert_eq!(reply, Err(MeshError::NotPaired(small.local_id())));
    until("all ended", || small.open_connections() == 0).await;
    assert!(ask(&big, small.local_id()).await.is_err());
    for mesh in [&small, &big] {
        mesh.close().await;
    }
}

/// The replaced connection is dead (the app was killed): a request on it
/// fails after the usual moment and doesn't wait for an answer.
#[tokio::test]
async fn a_request_on_a_dead_connection_that_was_replaced_fails_soon() {
    let store = aitvaras_mesh::MemorySecretStore::new();
    let load = || DeviceIdentity::load_or_create(&store).expect("identity");
    let start = |id| QuicMesh::start(id, TrustStore::new(), QuicConfig::outgoing_only(loopback()));
    let (me, rx) = listener().await;
    let _seen = echo(rx);
    let at = me.local_addr().expect("addr");
    let (relay, on) = switched_relay(at, Duration::ZERO).await;
    let (old, rx) = start(load()).await.expect("start");
    say("old", rx);
    old.pair(&me.open_pairing(vec![relay])).await.expect("pair");
    let device = old.local_id();
    assert_eq!(ask(&me, device).await, Ok(b"old".to_vec()));
    on.store(false, Ordering::SeqCst);
    let request = tokio::spawn({
        let me = me.clone();
        async move { me.request(device, b"never".to_vec(), 4 * DEADLINE).await }
    });

    let (new, rx) = start(load()).await.expect("start");
    say("new", rx);
    new.trust().pin(me.local_id());
    new.set_peer_addrs(me.local_id(), vec![at]);
    ask(&new, me.local_id()).await.expect("it comes in");
    // Well before a silent connection would end by itself (15 s).
    let reply = tokio::time::timeout(Duration::from_secs(8), request).await;
    let reply = reply.expect("soon").expect("join");
    assert_eq!(reply, Err(MeshError::Offline(device)));
    assert_eq!(ask(&me, device).await, Ok(b"new".to_vec()));
    for mesh in [&me, &old, &new] {
        mesh.close().await;
    }
}

/// Both dial at once, many times: every request is answered, and both end
/// up with the same single connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_devices_that_dial_at_once_end_up_with_one_connection() {
    let rounds = (0..40).map(|_| {
        tokio::spawn(async {
            let (a, rx) = listener().await;
            say("a", rx);
            let (b, rx) = listener().await;
            say("b", rx);
            for (one, other) in [(&a, &b), (&b, &a)] {
                one.trust().pin(other.local_id());
                one.set_peer_addrs(other.local_id(), vec![other.local_addr().expect("addr")]);
            }
            let (to_b, to_a) = tokio::join!(ask(&a, b.local_id()), ask(&b, a.local_id()));
            assert_eq!(to_b, Ok(b"b".to_vec()));
            assert_eq!(to_a, Ok(b"a".to_vec()));
            let crossed = a.stats().connections == 2;
            until("one left", || {
                a.open_connections() == 1 && b.open_connections() == 1
            })
            .await;
            let dialed = a.stats().connect_attempts + b.stats().connect_attempts;
            assert_eq!(ask(&a, b.local_id()).await, Ok(b"b".to_vec()));
            assert_eq!(ask(&b, a.local_id()).await, Ok(b"a".to_vec()));
            assert_eq!(
                a.stats().connect_attempts + b.stats().connect_attempts,
                dialed,
                "both still use the one that's left"
            );
            a.close().await;
            b.close().await;
            crossed
        })
    });
    let mut crossed = 0;
    for round in rounds.collect::<Vec<_>>() {
        crossed += usize::from(round.await.expect("round"));
    }
    assert!(crossed > 0, "they never dialed at once");
}

/// A relay to `target` that holds back what the dialing side sends once the
/// target answered its handshake, until it's released.
async fn stalling_relay(
    target: SocketAddr,
) -> (
    SocketAddr,
    Arc<AtomicBool>,
    tokio::sync::oneshot::Sender<()>,
) {
    let sock = UdpSocket::bind(loopback()).await.expect("relay");
    let addr = sock.local_addr().expect("addr");
    let stalled = Arc::new(AtomicBool::new(false));
    let (release, mut released) = tokio::sync::oneshot::channel();
    let holds = stalled.clone();
    tokio::spawn(async move {
        let (mut client, mut open) = (None, false);
        let mut held: Vec<Vec<u8>> = Vec::new();
        let mut buf = vec![0u8; 65_536];
        loop {
            tokio::select! {
                _ = &mut released, if !open => {
                    open = true;
                    for data in held.drain(..) {
                        let _ = sock.send_to(&data, target).await;
                    }
                }
                got = sock.recv_from(&mut buf) => {
                    let Ok((n, from)) = got else { return };
                    if from != target {
                        client = Some(from);
                        if !open && holds.load(Ordering::SeqCst) {
                            held.push(buf[..n].to_vec());
                        } else {
                            let _ = sock.send_to(&buf[..n], target).await;
                        }
                    } else if let Some(to) = client {
                        // Its part of the handshake, not the small packet
                        // that checks the address.
                        if n >= 1000 {
                            holds.store(true, Ordering::SeqCst);
                        }
                        let _ = sock.send_to(&buf[..n], to).await;
                    }
                }
            }
        }
    });
    (addr, stalled, release)
}

/// A device connects in, and this one gets a new key and pins the device
/// again before the handshake ends: the connection was made with the old
/// key, so it doesn't count and nothing sent over it arrives.
#[tokio::test]
async fn a_handshake_with_the_old_key_doesnt_count_once_it_ends() {
    let (me, rx) = listener().await;
    let seen = echo(rx);
    let (device, _rx) = phone().await;
    let (at, stalled, release) = stalling_relay(me.local_addr().expect("addr")).await;
    let old = me.local_id();
    me.trust().pin(device.local_id());
    device.trust().pin(old);
    device.set_peer_addrs(old, vec![at]);
    let request = tokio::spawn({
        let device = device.clone();
        async move { ask(&device, old).await }
    });
    until("it stalls", || stalled.load(Ordering::SeqCst)).await;
    me.replace_identity(DeviceIdentity::generate().expect("identity"))
        .expect("new key");
    me.trust().pin(device.local_id());
    release.send(()).expect("relay");
    assert_eq!(
        request.await.expect("join"),
        Err(MeshError::NotPaired(old)),
        "refused, not lost on the way"
    );
    assert_eq!(count(&seen), 0);
    assert_eq!(me.stats().connections, 0);
    for mesh in [&me, &device] {
        mesh.close().await;
    }
}

/// A UDP relay between the phone and the server. Records what the phone
/// sends (for replay) and everything in both directions (to look for
/// plaintext).
async fn recording_relay(target: SocketAddr) -> (SocketAddr, Capture, Capture) {
    let sock = UdpSocket::bind(loopback()).await.expect("relay");
    let addr = sock.local_addr().expect("addr");
    let log = Arc::new(Mutex::new(Vec::new()));
    let all = Arc::new(Mutex::new(Vec::new()));
    let rec = log.clone();
    let rec_all = all.clone();
    tokio::spawn(async move {
        let mut client: Option<SocketAddr> = None;
        let mut buf = vec![0u8; 65_536];
        while let Ok((n, from)) = sock.recv_from(&mut buf).await {
            if let Ok(mut all) = rec_all.lock() {
                all.push(buf[..n].to_vec());
            }
            if from == target {
                if let Some(c) = client {
                    let _ = sock.send_to(&buf[..n], c).await;
                }
            } else {
                client = Some(from);
                if let Ok(mut rec) = rec.lock() {
                    rec.push(buf[..n].to_vec());
                }
                let _ = sock.send_to(&buf[..n], target).await;
            }
        }
    });
    (addr, log, all)
}

#[tokio::test]
async fn replayed_datagrams_create_nothing() {
    let (server, rx) = listener().await;
    let seen = echo(rx);
    let (phone, _rp) = phone().await;
    let (relay, recorded, both_ways) = recording_relay(server.local_addr().expect("addr")).await;

    let link = server.open_pairing(vec![relay]);
    phone.pair(&link).await.expect("pair through the relay");
    let attachment_chunk =
        br#"{"type":"chunk","data":"ZXhhbXBsZSBhdHRhY2htZW50IGNodW5r","total":24}"#;
    let reply = phone
        .request(server.local_id(), attachment_chunk.to_vec(), DEADLINE)
        .await;
    assert_eq!(
        reply.expect("request"),
        [b"echo:".as_slice(), attachment_chunk.as_slice()].concat()
    );
    let presence = br#"{"type":"projectPresence","rows":[{"files":["src/example_presence.rs"]}]}"#;
    phone
        .request(server.local_id(), presence.to_vec(), DEADLINE)
        .await
        .expect("presence");
    let history = br#"{"type":"projectHistory","answer":{"page":{"entries":[{"text":"example history marker"}]}}}"#;
    phone
        .request(server.local_id(), history.to_vec(), DEADLINE)
        .await
        .expect("history");
    let connections = server.stats().connections;
    assert_eq!(count(&seen), 3);

    // Replay the whole capture (handshake, pairing, request) from another
    // address.
    let replayer = UdpSocket::bind(loopback()).await.expect("replayer");
    let capture = recorded.lock().expect("lock").clone();
    for datagram in &capture {
        replayer
            .send_to(datagram, server.local_addr().expect("addr"))
            .await
            .expect("send");
    }
    // A real request after the replay: if the replay had done anything,
    // it would show up before this one.
    let reply = phone
        .request(server.local_id(), b"twice".to_vec(), DEADLINE)
        .await;
    assert_eq!(reply.expect("still works"), b"echo:twice");
    assert_eq!(
        server.stats().connections,
        connections,
        "replay opened a connection"
    );
    let bodies: Vec<Vec<u8>> = seen
        .lock()
        .expect("lock")
        .iter()
        .map(|(_, b)| b.clone())
        .collect();
    assert_eq!(
        bodies,
        vec![
            attachment_chunk.to_vec(),
            presence.to_vec(),
            history.to_vec(),
            b"twice".to_vec()
        ],
        "replay was delivered"
    );
    assert!(!server.trust().is_pinned(&DeviceId::from_bytes([0; 32])));

    // Traffic capture: no message, reply, fingerprint or app name in clear.
    let wire = both_ways.lock().expect("lock").concat();
    let server_fp = server.local_id();
    for needle in [
        &b"ZXhhbXBsZSBhdHRhY2htZW50IGNodW5r"[..],
        b"projectPresence",
        b"projectHistory",
        b"example history marker",
        b"src/example_presence.rs",
        b"echo:",
        b"aitvaras",
        b"Aitvaras",
        server_fp.as_bytes(),
        phone.local_id().as_bytes(),
    ] {
        assert!(
            !wire.windows(needle.len()).any(|w| w == needle),
            "plaintext on the wire: {:?}",
            String::from_utf8_lossy(needle)
        );
    }
    server.close().await;
}

#[tokio::test]
async fn flood_of_unpaired_devices_does_not_lock_out_a_paired_one() {
    let id = DeviceIdentity::generate().expect("identity");
    let mut config = QuicConfig::listener(loopback());
    config.max_handshakes = 2;
    let (server, rx) = QuicMesh::start(id, TrustStore::new(), config)
        .await
        .expect("start");
    let seen = echo(rx);
    let (phone, _rp) = phone().await;
    phone.pair(&link_for(&server)).await.expect("pair");
    let addr = server.local_addr().expect("addr");

    let mut strangers = Vec::new();
    for _ in 0..24 {
        let server_id = server.local_id();
        strangers.push(tokio::spawn(async move {
            let (s, _r) = self::phone().await;
            s.trust().pin(server_id);
            s.set_peer_addrs(server_id, vec![addr]);
            let r = s.request(server_id, b"spam".to_vec(), DEADLINE).await;
            s.close().await;
            r
        }));
    }
    for s in strangers {
        let r = s.await.expect("join");
        assert!(r.is_err(), "a stranger got through");
    }
    let stats = server.stats();
    assert!(
        stats.handshakes_failed + stats.handshakes_refused >= 24,
        "{stats:?}"
    );
    let reply = phone
        .request(server.local_id(), b"me".to_vec(), DEADLINE)
        .await;
    assert_eq!(reply.expect("paired device still served"), b"echo:me");
    assert_eq!(count(&seen), 1);
    server.close().await;
}

#[tokio::test]
async fn strangers_during_an_open_window_cannot_pair_or_talk() {
    let (server, rx) = listener().await;
    let seen = echo(rx);
    let link = link_for(&server);

    // Strangers without the secret try while the window is open.
    // More wrong proofs than any small failure limit would allow.
    for _ in 0..6 {
        let (s, _r) = phone().await;
        let err = s.pair(&link.with_random_secret()).await;
        assert_eq!(err, Err(MeshError::Pairing(PairingError::WrongSecret)));
        // And a request on the same footing goes nowhere either.
        s.trust().pin(server.local_id());
        s.set_peer_addrs(server.local_id(), link.addrs.clone());
        assert!(
            s.request(server.local_id(), vec![], DEADLINE)
                .await
                .is_err()
        );
        s.close().await;
    }
    assert_eq!(count(&seen), 0);
    assert!(server.trust().pinned().is_empty());

    let (phone, _rp) = phone().await;
    phone
        .pair(&link)
        .await
        .expect("the real device still pairs");
    server.close().await;
}

/// Attack: a key removed for good (D11) answers a link the user shows,
/// secret and all. Only its device's new key gets in.
#[tokio::test]
async fn a_removed_key_never_pairs_again_and_its_new_key_does() {
    let (server, rx) = listener().await;
    let seen = echo(rx);
    let (phone, _rp) = phone().await;
    phone.pair(&link_for(&server)).await.expect("pair");
    server.remove(&phone.local_id());
    let old = phone.local_id();

    // Without the secret it's told nothing but that.
    let link = link_for(&server);
    let err = phone.pair(&link.with_random_secret()).await;
    assert_eq!(err, Err(PairingError::WrongSecret.into()));
    // With it, it's refused, and told why; the link stays good.
    let err = phone.pair(&link).await;
    assert_eq!(err, Err(PairingError::Removed.into()));
    assert!(!server.trust().is_pinned(&old));
    server.trust().pin(old);
    assert!(!server.trust().is_pinned(&old), "not even by a mistake");
    let err = phone.request(server.local_id(), vec![], DEADLINE).await;
    assert!(err.is_err(), "a removed key was served");
    assert_eq!(count(&seen), 0);

    phone
        .replace_identity(DeviceIdentity::generate().expect("identity"))
        .expect("replace");
    assert_ne!(phone.local_id(), old);
    phone.pair(&link).await.expect("the new key pairs");
    let reply = phone
        .request(server.local_id(), b"back".to_vec(), DEADLINE)
        .await;
    assert_eq!(reply.expect("served"), b"echo:back");
    server.close().await;
}

/// A listener that gets a new key keeps its port, drops everyone paired
/// with the old one, and no longer answers for it.
#[tokio::test]
async fn a_listener_with_a_new_key_keeps_its_port_and_no_pairing() {
    let (server, rx) = listener().await;
    let seen = echo(rx);
    let (phone, _rp) = phone().await;
    phone.pair(&link_for(&server)).await.expect("pair");
    let (old, addr) = (server.local_id(), server.local_addr().expect("addr"));
    let old_link = link_for(&server);
    phone
        .request(old, b"before".to_vec(), DEADLINE)
        .await
        .expect("paired");

    server
        .replace_identity(DeviceIdentity::generate().expect("identity"))
        .expect("replace");
    assert_eq!(server.local_addr().expect("addr"), addr);
    assert_ne!(server.local_id(), old);
    assert!(server.trust().pinned().is_empty());
    // The open connection is gone, the old key isn't there, and the link
    // shown before pairs nobody.
    let err = phone.request(old, b"after".to_vec(), DEADLINE).await;
    assert!(err.is_err(), "the old pairing still works");
    assert!(phone.pair(&old_link).await.is_err());

    phone.pair(&link_for(&server)).await.expect("pair again");
    let reply = phone
        .request(server.local_id(), b"hi".to_vec(), DEADLINE)
        .await;
    assert_eq!(reply.expect("served"), b"echo:hi");
    assert_eq!(count(&seen), 2);
    // And it signs with the new key.
    let signed = Mesh::sign(&server, b"x").expect("signature");
    let checks = |id| aitvaras_mesh::verify(&signed.certificate, &id, b"x", &signed.signature);
    assert!(checks(server.local_id()) && !checks(old));
    server.close().await;
}

/// Addresses that never answer, or answer with another device's key,
/// listed before the right one don't keep a device from being reached
/// in time (#159: devices record several addresses, some stale).
#[tokio::test]
async fn silent_and_foreign_addresses_first_still_reach_the_device() {
    let (server, rx_s) = listener().await;
    let (joiner, _rx_p) = phone().await;
    let _seen = echo(rx_s);
    // Paired without a connection yet, as with a device learned from the
    // replicated list.
    joiner.trust().pin(server.local_id());
    server.trust().pin(joiner.local_id());
    let (other, _rx_o) = listener().await;
    // Two sockets that swallow every packet, and a device with another key.
    let silent = [
        UdpSocket::bind(loopback()).await.expect("bind"),
        UdpSocket::bind(loopback()).await.expect("bind"),
    ];
    let mut addrs: Vec<SocketAddr> = silent
        .iter()
        .map(|s| s.local_addr().expect("addr"))
        .collect();
    addrs.push(other.local_addr().expect("addr"));
    addrs.push(server.local_addr().expect("addr"));
    joiner.set_peer_addrs(server.local_id(), addrs);
    let started = std::time::Instant::now();
    let reply = joiner
        .request(server.local_id(), b"hi".to_vec(), DEADLINE)
        .await;
    assert_eq!(reply.expect("reached"), b"echo:hi");
    assert!(
        started.elapsed() < CONNECT_TIMEOUT,
        "{:?}",
        started.elapsed()
    );

    // Only silent addresses: offline within the connect timeout.
    let (lonely, _rx_l) = phone().await;
    lonely.trust().pin(server.local_id());
    lonely.set_peer_addrs(
        server.local_id(),
        silent
            .iter()
            .map(|s| s.local_addr().expect("addr"))
            .collect(),
    );
    let started = std::time::Instant::now();
    let err = lonely
        .request(server.local_id(), b"hi".to_vec(), DEADLINE)
        .await;
    assert_eq!(err, Err(MeshError::Offline(server.local_id())));
    assert!(started.elapsed() < CONNECT_TIMEOUT + Duration::from_secs(1));
    server.close().await;
    other.close().await;
    joiner.close().await;
    lonely.close().await;
}

/// A VPN on a phone that just woke up takes a few seconds to pass packets.
/// The first dial falls into that gap; the device counts as offline only
/// for a moment more, not for the whole back-off of one that stays away.
#[tokio::test]
async fn a_path_that_opens_late_is_used_soon() {
    let (server, rx_s) = listener().await;
    let (phone, _rx_p) = phone().await;
    let _seen = echo(rx_s);
    phone.trust().pin(server.local_id());
    server.trust().pin(phone.local_id());
    let (tunnel, open) = switched_relay(server.local_addr().expect("addr"), Duration::ZERO).await;
    open.store(false, Ordering::SeqCst);
    phone.set_peer_addrs(server.local_id(), vec![tunnel]);

    let ask = || phone.request(server.local_id(), b"hi".to_vec(), DEADLINE);
    assert!(ask().await.is_err());
    open.store(true, Ordering::SeqCst);
    let opened = std::time::Instant::now();
    while ask().await.is_err() {
        // Well within the 10 s of a device that stays away, with room for a
        // busy machine, where one more dial can fail.
        assert!(
            opened.elapsed() < Duration::from_secs(8),
            "still offline {:?} after the path opened",
            opened.elapsed()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    server.close().await;
    phone.close().await;
}

/// The phone changes networks while a dial over the old one still runs. That
/// dial fails, but it says nothing about the new network.
#[tokio::test]
async fn a_dial_from_before_looking_again_doesnt_count() {
    let (server, rx_s) = listener().await;
    let (phone, _rx_p) = phone().await;
    let _seen = echo(rx_s);
    phone.trust().pin(server.local_id());
    server.trust().pin(phone.local_id());
    let silent = UdpSocket::bind(loopback()).await.expect("bind");
    phone.set_peer_addrs(server.local_id(), vec![silent.local_addr().expect("addr")]);
    let early = tokio::spawn({
        let (phone, to) = (phone.clone(), server.local_id());
        async move { phone.request(to, b"hi".to_vec(), DEADLINE).await }
    });
    while phone.stats().connect_attempts == 0 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    phone.set_peer_addrs(server.local_id(), vec![server.local_addr().expect("addr")]);
    phone.check_connections().await;
    // Waits for the old dial, then dials itself.
    let _ = phone
        .request(server.local_id(), b"hi".to_vec(), DEADLINE * 2)
        .await;
    assert!(early.await.expect("task").is_err());
    assert_eq!(phone.stats().connect_attempts, 2, "it dialed again");

    server.close().await;
    phone.close().await;
}

/// Waking up or changing the
/// network ends the back-off: what failed before says nothing about now.
#[tokio::test]
async fn looking_again_forgets_that_a_device_was_offline() {
    let (server, rx_s) = listener().await;
    let (phone, _rx_p) = phone().await;
    let _seen = echo(rx_s);
    phone.trust().pin(server.local_id());
    server.trust().pin(phone.local_id());
    let (tunnel, open) = switched_relay(server.local_addr().expect("addr"), Duration::ZERO).await;
    open.store(false, Ordering::SeqCst);
    phone.set_peer_addrs(server.local_id(), vec![tunnel]);

    let ask = || phone.request(server.local_id(), b"hi".to_vec(), DEADLINE);
    assert!(ask().await.is_err());
    open.store(true, Ordering::SeqCst);
    let dials = phone.stats().connect_attempts;
    assert!(ask().await.is_err());
    assert_eq!(phone.stats().connect_attempts, dials, "the back-off holds");
    phone.check_connections().await;
    let _ = ask().await;
    assert!(phone.stats().connect_attempts > dials, "dialed at once");

    server.close().await;
    phone.close().await;
}

/// A device that connects in while this one still dials it (it was just
/// starting up) is online: the dial that fails afterwards neither fails
/// the call nor marks it offline (#159: a server back from a restart).
#[tokio::test]
async fn a_device_that_connects_in_during_a_dial_is_online() {
    let (a, rx_a) = listener().await;
    let (b, rx_b) = listener().await;
    let _ea = echo(rx_a);
    let _eb = echo(rx_b);
    a.trust().pin(b.local_id());
    b.trust().pin(a.local_id());
    // A still has B's address from before B restarted: nothing answers.
    let gone = UdpSocket::bind(loopback()).await.expect("bind");
    a.set_peer_addrs(b.local_id(), vec![gone.local_addr().expect("addr")]);
    b.set_peer_addrs(a.local_id(), vec![a.local_addr().expect("addr")]);
    let dialing = {
        let a = a.clone();
        let to = b.local_id();
        tokio::spawn(async move { a.request(to, b"first".to_vec(), DEADLINE).await })
    };
    // B, back up, reaches A while A's dial still runs.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let reply = b.request(a.local_id(), b"back".to_vec(), DEADLINE).await;
    assert_eq!(reply.expect("b->a"), b"echo:back");
    assert_eq!(
        dialing.await.expect("join").expect("the dial gives way"),
        b"echo:first"
    );
    let reply = a.request(b.local_id(), b"again".to_vec(), DEADLINE).await;
    assert_eq!(reply.expect("not marked offline"), b"echo:again");
    a.close().await;
    b.close().await;
}

/// Attack: someone on the network records two devices that learned each
/// other's keys and addresses from the replicated list (#159) and never
/// paired directly. Nothing they say is readable, and replaying it opens
/// nothing and delivers nothing, before and after the key is removed.
#[tokio::test]
async fn devices_that_never_paired_directly_leak_nothing_and_cant_be_replayed() {
    let (server, rx) = listener().await;
    let seen = echo(rx);
    let (phone, _rp) = phone().await;
    let (relay, recorded, both_ways) = recording_relay(server.local_addr().expect("addr")).await;
    server.trust().pin(phone.local_id());
    phone.trust().pin(server.local_id());
    phone.set_peer_addrs(server.local_id(), vec![relay]);
    let record = format!(
        r#"{{"field":"addrs","meshId":"{}","value":["192.0.2.7:4000"]}}"#,
        phone.local_id().to_hex()
    );
    phone
        .request(server.local_id(), record.clone().into_bytes(), DEADLINE)
        .await
        .expect("a learned device is reached");

    let replay = async || {
        let replayer = UdpSocket::bind(loopback()).await.expect("replayer");
        let capture = recorded.lock().expect("lock").clone();
        assert!(!capture.is_empty());
        for datagram in &capture {
            replayer
                .send_to(datagram, server.local_addr().expect("addr"))
                .await
                .expect("send");
        }
    };
    let connections = server.stats().connections;
    replay().await;
    // A real request afterwards: anything the replay did shows up first.
    phone
        .request(server.local_id(), b"next".to_vec(), DEADLINE)
        .await
        .expect("still works");
    assert_eq!(server.stats().connections, connections);
    assert_eq!(count(&seen), 2, "only the two real requests");

    server.remove(&phone.local_id());
    replay().await;
    phone
        .request(server.local_id(), b"removed".to_vec(), DEADLINE)
        .await
        .expect_err("a removed key gets no answer");
    assert_eq!(server.stats().connections, connections);
    assert_eq!(count(&seen), 2, "nothing more was delivered");

    let wire = both_ways.lock().expect("lock").concat();
    let hex = phone.local_id().to_hex();
    for needle in [
        record.as_bytes(),
        b"addrs",
        b"meshId",
        b"192.0.2.7",
        hex.as_bytes(),
        phone.local_id().as_bytes(),
        server.local_id().as_bytes(),
    ] {
        assert!(
            !wire.windows(needle.len()).any(|w| w == needle),
            "plaintext on the wire: {:?}",
            String::from_utf8_lossy(needle)
        );
    }
    server.close().await;
    phone.close().await;
}

/// A key that only waits (D9) may connect and isn't trusted. Removed, it's
/// told by whom, once; a removed key gets no connection, and so no second
/// goodbye. None of it can be read on the wire.
#[tokio::test]
async fn a_waiting_device_connects_untrusted_and_hears_who_removed_it() {
    let (server, rx) = listener().await;
    let seen = echo(rx);
    server.trust().hold_pairings();
    let (phone, _rp) = phone().await;
    phone.trust().hold_pairings();
    let (relay, _recorded, both_ways) = recording_relay(server.local_addr().expect("addr")).await;
    let mut link = link_for(&server);
    link.addrs = vec![relay];
    phone.pair(&link).await.expect("pair");
    assert!(server.trust().pinned().is_empty() && phone.trust().pinned().is_empty());
    assert_eq!(server.trust().waiting(), [phone.local_id()]);
    phone
        .request(server.local_id(), b"may I".to_vec(), DEADLINE)
        .await
        .expect("it may ask");

    let mut said = phone.farewells();
    let by = "The kitchen display";
    let before = std::time::Instant::now();
    server.dismiss(&phone.local_id(), by);
    assert!(before.elapsed() < Duration::from_millis(200), "it waited");
    tokio::time::timeout(DEADLINE, said.changed())
        .await
        .expect("told")
        .expect("open");
    let heard = said.borrow_and_update().clone().expect("a goodbye");
    assert_eq!(
        (heard.from, heard.to, heard.by.as_str()),
        (server.local_id(), phone.local_id(), by)
    );
    for _ in 0..2 {
        phone
            .request(server.local_id(), b"again".to_vec(), DEADLINE)
            .await
            .expect_err("a removed key");
    }
    assert!(!said.has_changed().expect("open"), "told once");
    assert_eq!(count(&seen), 1);

    // A device that's gone isn't waited for or dialed.
    let (gone, _rg) = self::phone().await;
    server.trust().wait(gone.local_id());
    let before = std::time::Instant::now();
    server.dismiss(&gone.local_id(), by);
    assert!(before.elapsed() < Duration::from_millis(200));
    assert!(server.trust().waiting().is_empty());

    let wire = both_ways.lock().expect("lock").concat();
    for needle in [by.as_bytes(), b"may I", phone.local_id().as_bytes()] {
        assert!(!wire.windows(needle.len()).any(|w| w == needle));
    }
    server.close().await;
    phone.close().await;
    gone.close().await;
}

/// A Mac listens only now and then (D9): nothing answers before it starts
/// and after it stops, also with a new key, and open connections stay.
#[tokio::test]
async fn a_mac_answers_only_while_it_listens() {
    let start = async || {
        let id = DeviceIdentity::generate().expect("identity");
        QuicMesh::start(id, TrustStore::new(), QuicConfig::on_demand(loopback()))
            .await
            .expect("start mac")
    };
    let (mac, rx) = start().await;
    let _seen = echo(rx);
    let (phone, _rx) = phone().await;
    assert!(mac.listens_on_demand() && !mac.is_listening());

    // A link alone opens nothing.
    let early = phone.pair(&link_for(&mac)).await;
    assert!(matches!(early, Err(MeshError::Offline(_))), "{early:?}");

    mac.set_listening(true).expect("listen");
    let mut window = mac.pairing_window();
    let link = link_for(&mac);
    assert!(window.borrow_and_update().is_some());
    phone.pair(&link).await.expect("pair");
    window.changed().await.expect("window");
    assert!(window.borrow_and_update().is_none(), "used");

    mac.set_listening(false).expect("stop");
    let over_the_open_one = phone
        .request(mac.local_id(), b"hi".to_vec(), DEADLINE)
        .await;
    assert_eq!(over_the_open_one.expect("still connected"), b"echo:hi");
    let (late, _rx) = start().await;
    mac.trust().pin(late.local_id());
    late.trust().pin(mac.local_id());
    late.set_peer_addrs(mac.local_id(), vec![mac.local_addr().expect("addr")]);
    let refused = late.request(mac.local_id(), b"hi".to_vec(), DEADLINE).await;
    assert!(matches!(refused, Err(MeshError::Offline(_))), "{refused:?}");

    // A new key doesn't start it either.
    let port = mac.local_addr().expect("addr").port();
    mac.replace_identity(DeviceIdentity::generate().expect("identity"))
        .expect("new key");
    assert!(!mac.is_listening());
    let (other, _rx) = start().await;
    let again = other.pair(&link_for(&mac)).await;
    assert!(matches!(again, Err(MeshError::Offline(_))), "{again:?}");
    mac.set_listening(true).expect("listen");
    let (other, _rx) = start().await;
    other.pair(&link_for(&mac)).await.expect("pair");
    assert_eq!(mac.local_addr().expect("addr").port(), port);

    let (server, _rx) = listener().await;
    assert!(server.set_listening(false).is_err(), "a server always does");
}

/// "Reachable on" (D9): a device that connects to an address the user
/// didn't choose gets no answer, also with a paired key and an open pairing
/// link, and an address that is gone opens no other.
#[tokio::test]
async fn only_the_chosen_addresses_answer() {
    let id = DeviceIdentity::generate().expect("identity");
    let everywhere = SocketAddr::from(([0u16; 8], 0));
    let config = QuicConfig::listener(everywhere);
    let (server, rx) = QuicMesh::start(id, TrustStore::new(), config)
        .await
        .expect("start");
    let _seen = echo(rx);
    let at = SocketAddr::from(([127, 0, 0, 1], server.port().expect("port")));

    let gone: std::net::IpAddr = "192.0.2.1".parse().expect("ip");
    server.set_reach(vec![gone]);
    assert_eq!(server.reachable_addrs().expect("addrs"), vec![]);
    let (first, _rx) = phone().await;
    let refused = first.pair(&server.open_pairing(vec![at])).await;
    assert!(matches!(refused, Err(MeshError::Offline(_))), "{refused:?}");
    assert_eq!(server.stats().handshakes_failed, 0, "nothing was answered");

    server.set_reach(vec![gone, at.ip()]);
    first
        .pair(&server.open_pairing(vec![at]))
        .await
        .expect("pair");
    let (paired, _rx) = phone().await;
    paired
        .pair(&server.open_pairing(vec![at]))
        .await
        .expect("pair");
    // An open connection stays; a new one of a paired device doesn't.
    server.set_reach(vec![gone]);
    let open = paired
        .request(server.local_id(), b"hi".to_vec(), DEADLINE)
        .await;
    assert_eq!(open.expect("still connected"), b"echo:hi");
    first.trust().pin(server.local_id());
    server.revoke(&first.local_id());
    server.trust().pin(first.local_id());
    first.set_peer_addrs(server.local_id(), vec![at]);
    let refused = first
        .request(server.local_id(), b"hi".to_vec(), DEADLINE)
        .await;
    assert!(refused.is_err(), "{refused:?}");

    // All of them again.
    server.set_reach(Vec::new());
    let (late, _rx) = phone().await;
    late.pair(&server.open_pairing(vec![at]))
        .await
        .expect("pair");
}

/// macOS lets a socket for every network have a port another program holds
/// for IPv4 only, which then gets what's meant for this device (#416).
#[tokio::test]
async fn a_port_held_for_ipv4_is_refused_and_a_free_one_answers_there() {
    let all = |port: u16| SocketAddr::from(([0u16; 8], port));
    let held = std::net::UdpSocket::bind(("0.0.0.0", 0)).expect("bind");
    let port = held.local_addr().expect("addr").port();
    let start = async |config| {
        let id = DeviceIdentity::generate().expect("identity");
        QuicMesh::start(id, TrustStore::new(), config).await
    };
    for config in [
        QuicConfig::listener(all(port)),
        QuicConfig::on_demand(all(port)),
        QuicConfig::outgoing_only(all(port)),
    ] {
        assert!(matches!(start(config).await, Err(MeshError::Setup(_))));
    }

    let (mac, rx) = start(QuicConfig::listener(all(0))).await.expect("start");
    let _seen = echo(rx);
    let first = mac.port().expect("port");
    assert!(mac.set_port(port).is_err(), "taken while it runs too");
    assert_eq!(mac.port().expect("port"), first);
    drop(held);
    mac.set_port(port).expect("free now");
    for port in [first, port] {
        let (other, _rx) = phone().await;
        let ipv4 = SocketAddr::from(([127, 0, 0, 1], port));
        other
            .pair(&mac.open_pairing(vec![ipv4]))
            .await
            .expect("reached over IPv4");
    }
    mac.close().await;
}

/// A new port answers at once and is the one others are told; the first
/// one keeps answering for those that don't know it yet. Both follow
/// listening and a new key, and a taken port changes nothing.
#[tokio::test]
async fn a_new_port_answers_beside_the_first() {
    let id = DeviceIdentity::generate().expect("identity");
    let (mac, rx) = QuicMesh::start(id, TrustStore::new(), QuicConfig::on_demand(loopback()))
        .await
        .expect("start");
    let _seen = echo(rx);
    let first = mac.local_addr().expect("addr");
    let taken = std::net::UdpSocket::bind(loopback()).expect("bind");
    let free = {
        let probe = std::net::UdpSocket::bind(loopback()).expect("bind");
        probe.local_addr().expect("addr")
    };
    assert!(
        mac.set_port(taken.local_addr().expect("addr").port())
            .is_err()
    );
    assert_eq!(mac.port().expect("port"), first.port());

    mac.set_port(free.port()).expect("move");
    mac.set_port(free.port()).expect("again changes nothing");
    assert_eq!(mac.reachable_addrs().expect("addrs"), vec![free]);
    // It doesn't listen yet, on either.
    for at in [first, free] {
        let (other, _rx) = phone().await;
        let early = other.pair(&mac.open_pairing(vec![at])).await;
        assert!(matches!(early, Err(MeshError::Offline(_))), "{early:?}");
    }
    mac.set_listening(true).expect("listen");
    mac.replace_identity(DeviceIdentity::generate().expect("identity"))
        .expect("new key");
    for at in [first, free] {
        let (other, _rx) = phone().await;
        other.pair(&mac.open_pairing(vec![at])).await.expect("pair");
    }
    // Back to the first: the other one ends.
    mac.set_port(first.port()).expect("back");
    assert_eq!(mac.port().expect("port"), first.port());
    let (other, _rx) = phone().await;
    let gone = other.pair(&mac.open_pairing(vec![free])).await;
    assert!(gone.is_err(), "{gone:?}");

    let fixed = QuicConfig {
        fixed_port: true,
        ..QuicConfig::listener(loopback())
    };
    let id = DeviceIdentity::generate().expect("identity");
    let (server, _rx) = QuicMesh::start(id, TrustStore::new(), fixed)
        .await
        .expect("start");
    assert!(server.set_port(free.port()).is_err());
}

const MS: fn(u64) -> Duration = Duration::from_millis;

/// Fast enough to watch, slow enough for a busy machine.
fn quick() -> Pace {
    Pace {
        every: MS(150),
        within: MS(1500),
        resting_every: Duration::from_secs(60),
        resting_within: MS(1500),
    }
}

/// A listener and a phone that reaches it only through a relay, which can
/// go silent and counts what it passes on.
struct Line {
    server: QuicMesh,
    phone: QuicMesh,
    on: Arc<AtomicBool>,
    packets: Arc<std::sync::atomic::AtomicUsize>,
}

async fn line(pace: Pace) -> Line {
    let start = |mut config: QuicConfig| {
        config.pace = pace;
        let id = DeviceIdentity::generate().expect("identity");
        QuicMesh::start(id, TrustStore::new(), config)
    };
    let (server, rx) = start(QuicConfig::listener(loopback()))
        .await
        .expect("server");
    echo(rx);
    let (phone, rx) = start(QuicConfig::outgoing_only(loopback()))
        .await
        .expect("phone");
    echo(rx);
    let target = server.local_addr().expect("addr");
    let sock = UdpSocket::bind(loopback()).await.expect("relay");
    let relay = sock.local_addr().expect("addr");
    let on = Arc::new(AtomicBool::new(true));
    let packets = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (passes, passed) = (on.clone(), packets.clone());
    tokio::spawn(async move {
        let mut client = None;
        let mut buf = vec![0u8; 65_536];
        while let Ok((n, from)) = sock.recv_from(&mut buf).await {
            if from != target {
                client = Some(from);
            }
            let to = if from == target { client } else { Some(target) };
            if let (true, Some(to)) = (passes.load(Ordering::SeqCst), to) {
                passed.fetch_add(1, Ordering::SeqCst);
                let _ = sock.send_to(&buf[..n], to).await;
            }
        }
    });
    phone
        .pair(&server.open_pairing(vec![relay]))
        .await
        .expect("pair");
    Line {
        server,
        phone,
        on,
        packets,
    }
}

impl Line {
    fn rests(&self) -> bool {
        self.server
            .resting()
            .borrow()
            .contains(&self.phone.local_id())
    }

    /// What passes within a second, once what is on its way has arrived.
    async fn packets_in_a_second(&self) -> usize {
        tokio::time::sleep(MS(500)).await;
        let before = self.packets.load(Ordering::SeqCst);
        tokio::time::sleep(MS(1000)).await;
        self.packets.load(Ordering::SeqCst) - before
    }

    async fn close(&self) {
        self.server.close().await;
        self.phone.close().await;
    }
}

/// A phone whose app isn't on screen is left alone between the rare
/// checks, over the same connection, and still reached at once.
#[tokio::test]
async fn a_resting_device_gets_no_packets_it_doesnt_need() {
    let l = line(quick()).await;
    assert!(l.packets_in_a_second().await >= 4, "kept up while in use");

    l.phone.set_resting(true);
    until("the server knows", || l.rests()).await;
    assert_eq!(l.packets_in_a_second().await, 0, "woken for nothing");
    let news = l
        .server
        .request(l.phone.local_id(), b"news".to_vec(), DEADLINE)
        .await;
    assert_eq!(news.expect("reached"), b"echo:news");

    l.phone.set_resting(false);
    until("in use again", || !l.rests()).await;
    assert!(l.packets_in_a_second().await >= 4, "kept up again");
    assert_eq!(l.phone.stats().connect_attempts, 1, "one connection");
    l.close().await;
}

/// The other device finds out that a phone is gone, in use or resting, and
/// then doesn't believe it rests any more.
#[tokio::test]
async fn a_device_that_went_silent_is_noticed_resting_or_not() {
    for rests in [false, true] {
        let l = line(Pace {
            resting_every: MS(300),
            ..quick()
        })
        .await;
        l.phone.set_resting(rests);
        until("the server knows", || l.rests() == rests).await;
        tokio::time::sleep(MS(1000)).await;
        assert_eq!(l.server.open_connections(), 1, "it answers, so it stays");
        l.on.store(false, Ordering::SeqCst);
        until("noticed", || l.server.open_connections() == 0).await;
        until("forgotten", || !l.rests()).await;
        l.close().await;
    }
}

/// After a sleep the phone asks: a connection that died meanwhile ends, and
/// the next one tells the other device again that the phone rests.
#[tokio::test]
async fn a_dead_connection_is_found_on_waking_and_the_next_one_rests_too() {
    let l = line(quick()).await;
    l.phone.set_resting(true);
    until("the server knows", || l.rests()).await;
    l.phone.check_connections().await;
    assert_eq!(l.phone.open_connections(), 1, "a live one stays");

    l.on.store(false, Ordering::SeqCst);
    tokio::time::timeout(DEADLINE, l.phone.check_connections())
        .await
        .expect("answers in time");
    until("ended", || l.phone.open_connections() == 0).await;
    l.server.check_connections().await;
    until("forgotten", || !l.rests()).await;

    l.on.store(true, Ordering::SeqCst);
    l.phone
        .request(l.server.local_id(), b"hi".to_vec(), DEADLINE)
        .await
        .expect("reconnects");
    until("it knows again", || l.rests()).await;
    l.close().await;
}

/// The other device is gone without a word while this one rests and so
/// doesn't check: the first request without an answer finds out, and the
/// next one gets a new connection. One that is only slow keeps its own.
#[tokio::test]
async fn an_unanswered_request_finds_a_dead_connection_while_resting() {
    let l = line(quick()).await;
    l.phone.set_resting(true);
    until("the server knows", || l.rests()).await;
    let ask = async |within| {
        let to = l.server.local_id();
        l.phone.request(to, b"hi".to_vec(), within).await
    };
    l.on.store(false, Ordering::SeqCst);
    assert_eq!(ask(MS(200)).await, Err(MeshError::Timeout));
    l.on.store(true, Ordering::SeqCst);
    tokio::time::sleep(MS(1700)).await;
    assert_eq!(l.phone.open_connections(), 1, "it was only slow");

    l.on.store(false, Ordering::SeqCst);
    assert_eq!(ask(MS(200)).await, Err(MeshError::Timeout));
    until("ended", || l.phone.open_connections() == 0).await;
    l.on.store(true, Ordering::SeqCst);
    assert_eq!(ask(DEADLINE).await, Ok(b"echo:hi".to_vec()));
    l.close().await;
}

/// A resting device may take long to wake: a request it doesn't answer in
/// time doesn't cost it the connection that brings it the news.
#[tokio::test]
async fn a_resting_device_that_wakes_slowly_keeps_its_connection() {
    let l = line(Pace {
        within: MS(200),
        resting_within: MS(4000),
        ..quick()
    })
    .await;
    l.phone.set_resting(true);
    until("the server knows", || l.rests()).await;
    l.on.store(false, Ordering::SeqCst);
    let to = l.phone.local_id();
    let hi = l.server.request(to, b"hi".to_vec(), MS(100)).await;
    assert_eq!(hi, Err(MeshError::Timeout));
    tokio::time::sleep(MS(500)).await;
    l.on.store(true, Ordering::SeqCst);
    let news = l.server.request(to, b"news".to_vec(), DEADLINE).await;
    assert_eq!(news, Ok(b"echo:news".to_vec()));
    assert_eq!(l.phone.stats().connect_attempts, 1, "the same connection");
    l.close().await;
}

/// A device says only of itself that it rests, and saying so keeps nothing
/// open: removed, it's cut off at once.
#[tokio::test]
async fn resting_counts_for_the_device_itself_and_not_against_its_removal() {
    let l = line(quick()).await;
    let (other, rx) = phone().await;
    echo(rx);
    other.pair(&link_for(&l.server)).await.expect("pair");
    l.phone.set_resting(true);
    until("the server knows", || l.rests()).await;
    assert_eq!(
        l.server.resting().borrow().len(),
        1,
        "the other one is in use"
    );

    l.server.revoke(&l.phone.local_id());
    until("cut off", || !l.rests()).await;
    let hi = l
        .phone
        .request(l.server.local_id(), b"hi".to_vec(), DEADLINE)
        .await;
    assert_eq!(hi, Err(MeshError::NotPaired(l.server.local_id())));
    assert!(!l.rests(), "a removed device's word counts for nothing");
    let there = l
        .server
        .request(other.local_id(), b"yo".to_vec(), DEADLINE)
        .await;
    assert_eq!(there.expect("still there"), b"echo:yo");
    other.close().await;
    l.close().await;
}

/// A paired device that says again and again that it rests and doesn't
/// can't hide that another one is gone.
#[tokio::test]
async fn a_restless_device_cant_hide_that_another_one_is_gone() {
    let l = line(quick()).await;
    let (restless, rx) = phone().await;
    echo(rx);
    restless.pair(&link_for(&l.server)).await.expect("pair");
    let flips = {
        let restless = restless.clone();
        tokio::spawn(async move {
            let mut rests = false;
            loop {
                rests = !rests;
                restless.set_resting(rests);
                tokio::time::sleep(MS(30)).await;
            }
        })
    };
    let mut seen = l.server.resting();
    seen.changed().await.expect("it does flip");
    l.on.store(false, Ordering::SeqCst);
    until("noticed", || l.server.open_connections() == 1).await;
    flips.abort();
    restless.close().await;
    l.close().await;
}

/// The request got lost and its sender gave up. When the way is free again on
/// the same connection, it must not arrive after all.
#[tokio::test]
async fn a_request_given_up_never_arrives_late() {
    let start = |id| QuicMesh::start(id, TrustStore::new(), QuicConfig::listener(loopback()));
    let identity = || DeviceIdentity::generate().expect("identity");
    let (a, _rx) = start(identity()).await.expect("start");
    let (b, rx) = start(identity()).await.expect("start");
    let seen = echo(rx);
    let (relay, on) = switched_relay(b.local_addr().expect("addr"), Duration::ZERO).await;
    a.pair(&b.open_pairing(vec![relay])).await.expect("pair");
    ask(&a, b.local_id()).await.expect("connected");
    let before = count(&seen);

    on.store(false, Ordering::SeqCst);
    let short = Duration::from_millis(300);
    let lost = a.request(b.local_id(), b"late".to_vec(), short).await;
    assert_eq!(lost, Err(MeshError::Timeout));
    on.store(true, Ordering::SeqCst);
    // What was lost is sent again before these are answered.
    until("back", || a.open_connections() >= 1).await;
    for _ in 0..3 {
        ask(&a, b.local_id()).await.expect("back");
        tokio::time::sleep(short).await;
    }
    assert_eq!(count(&seen), before + 3, "the late one arrived");
    assert_eq!(a.open_connections(), 1, "on the same connection");
    a.close().await;
    b.close().await;
}

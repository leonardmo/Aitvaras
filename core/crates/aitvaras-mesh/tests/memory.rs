//! The in-memory mesh: pairing and messaging rules, without sockets.

use std::time::Duration;

use aitvaras_mesh::{
    DeviceIdentity, Incoming, MemoryNetwork, Mesh, MeshError, OFFLINE_BACKOFF, PairingError,
};
use tokio::sync::mpsc;

const DEADLINE: Duration = Duration::from_secs(5);

fn id() -> aitvaras_mesh::DeviceId {
    DeviceIdentity::generate().expect("identity").id()
}

/// Answers every request with "echo:" + body until the inbox closes.
fn echo(mut rx: mpsc::Receiver<Incoming>) {
    tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            let mut reply = b"echo:".to_vec();
            reply.extend_from_slice(&msg.body);
            msg.reply(reply);
        }
    });
}

#[tokio::test]
async fn pair_then_exchange_both_ways() {
    let net = MemoryNetwork::new();
    let (a, rx_a) = net.join(id());
    let (b, rx_b) = net.join(id());
    echo(rx_a);
    echo(rx_b);

    let link = a.open_pairing();
    b.pair(&link).await.expect("pair");
    assert!(a.trust().is_pinned(&b.local_id()));
    assert!(b.trust().is_pinned(&a.local_id()));

    let reply = b.request(a.local_id(), b"hi".to_vec(), DEADLINE).await;
    assert_eq!(reply.expect("b->a"), b"echo:hi");
    let reply = a.request(b.local_id(), b"yo".to_vec(), DEADLINE).await;
    assert_eq!(reply.expect("a->b"), b"echo:yo");
    b.send(a.local_id(), b"one-way".to_vec(), DEADLINE)
        .await
        .expect("send");
}

#[tokio::test]
async fn wrong_secret_reused_link_and_unpaired_calls_fail() {
    let net = MemoryNetwork::new();
    let (a, _rx_a) = net.join(id());
    let (b, _rx_b) = net.join(id());
    let (c, _rx_c) = net.join(id());

    // Not paired: nothing goes through.
    let err = b.request(a.local_id(), vec![], DEADLINE).await;
    assert_eq!(err, Err(MeshError::NotTrusted(a.local_id())));

    let link = a.open_pairing();
    let err = b.pair(&link.with_random_secret()).await;
    assert_eq!(err, Err(MeshError::Pairing(PairingError::WrongSecret)));
    assert!(!a.trust().is_pinned(&b.local_id()));

    b.pair(&link).await.expect("pair");
    // The same link a second time (or by someone else) is useless.
    let err = c.pair(&link).await;
    assert_eq!(err, Err(MeshError::Pairing(PairingError::WindowClosed)));

    // One-sided pin (C pins A without A pinning C) is refused.
    c.trust().pin(a.local_id());
    let err = c.request(a.local_id(), vec![], DEADLINE).await;
    assert_eq!(err, Err(MeshError::NotPaired(a.local_id())));
}

#[tokio::test(start_paused = true)]
async fn offline_fails_fast_then_backs_off() {
    let net = MemoryNetwork::new();
    let (a, rx_a) = net.join(id());
    let (b, _rx_b) = net.join(id());
    echo(rx_a);
    b.pair(&a.open_pairing()).await.expect("pair");

    net.set_online(a.local_id(), false);
    let err = b.request(a.local_id(), vec![], DEADLINE).await;
    assert_eq!(err, Err(MeshError::Offline(a.local_id())));

    // Back online, but still in B's back-off: fails at once, no waiting.
    net.set_online(a.local_id(), true);
    let err = b.request(a.local_id(), vec![], DEADLINE).await;
    assert_eq!(err, Err(MeshError::Offline(a.local_id())));

    tokio::time::advance(OFFLINE_BACKOFF).await;
    let reply = b.request(a.local_id(), b"x".to_vec(), DEADLINE).await;
    assert_eq!(reply.expect("after back-off"), b"echo:x");
}

#[tokio::test(start_paused = true)]
async fn unanswered_request_times_out_and_dropped_one_is_an_error() {
    let net = MemoryNetwork::new();
    let (a, mut rx_a) = net.join(id());
    let (b, _rx_b) = net.join(id());
    b.pair(&a.open_pairing()).await.expect("pair");

    let call = tokio::spawn({
        let b = b.clone();
        let to = a.local_id();
        async move { b.request(to, vec![], Duration::from_secs(1)).await }
    });
    let held = rx_a.recv().await.expect("delivered");
    assert_eq!(call.await.expect("join"), Err(MeshError::Timeout));
    drop(held);

    let call = tokio::spawn({
        let b = b.clone();
        let to = a.local_id();
        async move { b.request(to, vec![], DEADLINE).await }
    });
    drop(rx_a.recv().await.expect("delivered"));
    assert!(matches!(
        call.await.expect("join"),
        Err(MeshError::Protocol(_))
    ));
}

#[tokio::test]
async fn oversized_message_is_refused_before_sending() {
    let net = MemoryNetwork::new();
    let (a, _rx_a) = net.join(id());
    let (b, _rx_b) = net.join(id());
    b.pair(&a.open_pairing()).await.expect("pair");
    let big = vec![0u8; aitvaras_mesh::MAX_MESSAGE_BYTES + 1];
    let err = b.request(a.local_id(), big, DEADLINE).await;
    assert!(matches!(err, Err(MeshError::TooLarge { .. })));
}

#[tokio::test]
async fn a_restart_drops_connections_and_version_checks() {
    let net = MemoryNetwork::new();
    let identity = DeviceIdentity::generate().expect("identity");
    let (a, rx) = net.join(identity.id());
    echo(rx);
    let (b, rx_b) = net.join(id());
    echo(rx_b);
    b.pair(&a.open_pairing()).await.expect("pair");
    check(&b, a.local_id()).await;
    check(&a, b.local_id()).await;
    drop(a);

    let (a, rx) = net.join_offline(identity);
    echo(rx);
    a.trust().pin(b.local_id());
    net.set_listening(a.local_id(), false);
    net.bring_back(a.local_id());
    assert!(!b.is_checked(&a.local_id()));
    assert!(!a.is_checked(&b.local_id()));
    // The restarted device no longer listens. The previous connection
    // must not let B reach it anyway.
    assert_eq!(
        b.request(a.local_id(), vec![], DEADLINE).await,
        Err(MeshError::Offline(a.local_id()))
    );
}

#[tokio::test]
async fn restart_ends_version_checks_and_keeps_a_listener_reachable() {
    let net = MemoryNetwork::new();
    let (a, rx) = net.join(id());
    let (b, rx_b) = net.join(id());
    echo(rx);
    echo(rx_b);
    b.pair(&a.open_pairing()).await.expect("pair");
    check(&b, a.local_id()).await;
    check(&a, b.local_id()).await;

    net.restart(a.local_id());
    // A new connection: versions are checked again, both ways.
    assert!(!b.is_checked(&a.local_id()));
    assert!(!a.is_checked(&b.local_id()));
    // A listening device is reachable at once: no back-off starts.
    let reply = b.request(a.local_id(), b"hi".to_vec(), DEADLINE).await;
    assert_eq!(reply.expect("reachable"), b"echo:hi");

    // One that only connects out isn't, until it connects again.
    net.set_listening(a.local_id(), false);
    net.restart(a.local_id());
    assert_eq!(
        b.request(a.local_id(), vec![], DEADLINE).await,
        Err(MeshError::Offline(a.local_id()))
    );
}

/// Exchanges a message and marks the versions as checked.
async fn check(mesh: &aitvaras_mesh::MemoryMesh, with: aitvaras_mesh::DeviceId) {
    let greet = mesh.request_with_check(with, vec![], DEADLINE).await;
    greet.expect("greet").1.mark();
    assert!(mesh.is_checked(&with));
}

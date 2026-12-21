//! Shared by the demo and the three-peer test with real servers.

use std::net::SocketAddr;
use std::time::Duration;

use aitvaras_mesh::{DeviceId, DeviceIdentity, Mesh, MeshError, QuicConfig, QuicMesh, TrustStore};

/// Try a fresh connection with the original key, even if the device's
/// own core would no longer dial. A local refusal, timeout or unreachable
/// address must not count as a refusal by the other device.
pub async fn refused_by(identity: DeviceIdentity, peers: &[(DeviceId, SocketAddr)]) {
    let (mesh, _inbox) = QuicMesh::start(
        identity,
        TrustStore::new(),
        QuicConfig::outgoing_only(([127, 0, 0, 1], 0).into()),
    )
    .await
    .expect("start");
    for &(peer, addr) in peers {
        mesh.trust().pin(peer);
        mesh.set_peer_addrs(peer, vec![addr]);
        assert!(mesh.trust().is_pinned(&peer));
        assert_eq!(
            mesh.request(peer, b"hello".to_vec(), Duration::from_secs(5))
                .await,
            Err(MeshError::NotPaired(peer))
        );
    }
    mesh.close().await;
}

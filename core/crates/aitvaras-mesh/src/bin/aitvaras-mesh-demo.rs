//! Two-process demo of pairing and messaging (#108). Not shipped.
//!
//! ```text
//! aitvaras-mesh-demo listen <state-dir> [bind]   # prints "LINK <link>"
//! aitvaras-mesh-demo join <state-dir> [link] [--bye]
//! ```
//!
//! State (identity in a 0600 file, pins, peer addresses) lives in the
//! state directory, so a second `join` without a link reconnects with the
//! pinned keys alone.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use aitvaras_mesh::{
    DeviceId, DeviceIdentity, FileSecretStore, Mesh, MeshError, PairingLink, QuicConfig, QuicMesh,
    TrustStore,
};

const DEADLINE: Duration = Duration::from_secs(10);

fn load_trust(dir: &Path) -> TrustStore {
    let trust = TrustStore::new();
    if let Ok(text) = std::fs::read_to_string(dir.join("pinned")) {
        text.lines()
            .filter_map(DeviceId::from_hex)
            .for_each(|id| trust.pin(id));
    }
    trust
}

fn save_trust(dir: &Path, trust: &TrustStore) -> std::io::Result<()> {
    let lines: Vec<String> = trust.pinned().iter().map(DeviceId::to_hex).collect();
    std::fs::write(dir.join("pinned"), lines.join("\n"))
}

fn load_peers(dir: &Path) -> Vec<(DeviceId, SocketAddr)> {
    let text = std::fs::read_to_string(dir.join("peers")).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (id, addr) = l.split_once(' ')?;
            Some((DeviceId::from_hex(id)?, addr.parse().ok()?))
        })
        .collect()
}

async fn start(
    dir: &Path,
    config: QuicConfig,
) -> Result<
    (
        QuicMesh,
        tokio::sync::mpsc::Receiver<aitvaras_mesh::Incoming>,
    ),
    MeshError,
> {
    std::fs::create_dir_all(dir).map_err(|e| MeshError::Setup(e.to_string()))?;
    let identity = DeviceIdentity::load_or_create(&FileSecretStore::new(dir.join("secrets")))?;
    QuicMesh::start(identity, load_trust(dir), config).await
}

async fn listen(dir: PathBuf, bind: SocketAddr) -> Result<(), MeshError> {
    let (mesh, mut rx) = start(&dir, QuicConfig::listener(bind)).await?;
    let link = mesh.open_pairing(vec![mesh.local_addr()?]);
    println!("LINK {}", link.encode());
    while let Some(msg) = rx.recv().await {
        let _ = save_trust(&dir, mesh.trust());
        let bye = msg.body == b"bye";
        let mut reply = b"echo:".to_vec();
        reply.extend_from_slice(&msg.body);
        msg.reply(reply);
        if bye {
            break;
        }
    }
    // Let the last reply reach the other process before closing.
    tokio::time::sleep(Duration::from_millis(200)).await;
    mesh.close().await;
    Ok(())
}

async fn join(dir: PathBuf, link: Option<String>, bye: bool) -> Result<(), MeshError> {
    let (mesh, _rx) = start(&dir, QuicConfig::outgoing_only(([127, 0, 0, 1], 0).into())).await?;
    let to = if let Some(link) = link {
        let link = PairingLink::parse(&link)?;
        mesh.pair(&link).await?;
        let _ = save_trust(&dir, mesh.trust());
        let peers: Vec<String> = link
            .addrs
            .iter()
            .map(|a| format!("{} {a}", link.listener))
            .collect();
        let _ = std::fs::write(dir.join("peers"), peers.join("\n"));
        println!("PAIRED");
        link.listener
    } else {
        let peers = load_peers(&dir);
        let (id, _) = *peers
            .first()
            .ok_or(MeshError::Setup("no saved peer".into()))?;
        mesh.set_peer_addrs(
            id,
            peers
                .iter()
                .filter(|(p, _)| *p == id)
                .map(|(_, a)| *a)
                .collect(),
        );
        id
    };
    let reply = mesh.request(to, b"hello".to_vec(), DEADLINE).await?;
    println!("REPLY {}", String::from_utf8_lossy(&reply));
    if bye {
        let reply = mesh.request(to, b"bye".to_vec(), DEADLINE).await?;
        println!("REPLY {}", String::from_utf8_lossy(&reply));
    }
    mesh.close().await;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["listen", dir] => listen(dir.into(), ([127, 0, 0, 1], 0).into()).await,
        ["listen", dir, bind] => match bind.parse() {
            Ok(bind) => listen(dir.into(), bind).await,
            Err(_) => Err(MeshError::Setup("bad bind address".into())),
        },
        ["join", dir, rest @ ..] => {
            let bye = rest.contains(&"--bye");
            let link = rest.iter().find(|a| **a != "--bye").map(|s| s.to_string());
            join(dir.into(), link, bye).await
        }
        _ => {
            eprintln!("usage: aitvaras-mesh-demo listen <dir> [bind] | join <dir> [link] [--bye]");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ERROR {e}");
            ExitCode::FAILURE
        }
    }
}

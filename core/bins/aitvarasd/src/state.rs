//! The state directory: identity (0600 file), database and its backups,
//! paired devices, the listening port and the control socket. Nothing in
//! it is configuration a person edits; that comes from paired apps.

use std::collections::BTreeMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use aitvaras_mesh::{DeviceId, TrustStore};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug)]
pub struct StateDir {
    root: PathBuf,
}

impl StateDir {
    /// Creates the directory (0700) if needed.
    pub fn open(root: &Path) -> std::io::Result<Self> {
        fs::create_dir_all(root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
        }
        Ok(StateDir {
            root: root.to_owned(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn database(&self) -> PathBuf {
        self.root.join("aitvaras.db")
    }
    pub fn backups(&self) -> PathBuf {
        self.root.join("backups")
    }
    pub fn secrets(&self) -> PathBuf {
        self.root.join("secrets")
    }
    /// Held by the running service, so a second `run` on the same state
    /// stops before it touches anything.
    pub fn lock_file(&self) -> PathBuf {
        self.root.join("aitvarasd.lock")
    }
    pub fn control_socket(&self) -> PathBuf {
        self.root.join("control.sock")
    }
    fn peers_file(&self) -> PathBuf {
        self.root.join("peers.json")
    }
    fn port_file(&self) -> PathBuf {
        self.root.join("port")
    }

    /// The port chosen on first start (D9: random, then kept).
    pub fn saved_port(&self) -> Option<u16> {
        fs::read_to_string(self.port_file())
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    pub fn save_port(&self, port: u16) -> std::io::Result<()> {
        write_atomic(&self.port_file(), port.to_string().as_bytes())
    }

    pub fn load_peers(&self) -> Peers {
        fs::read(self.peers_file())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save_peers(&self, peers: &Peers) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(peers).map_err(std::io::Error::other)?;
        write_atomic(&self.peers_file(), &bytes)
    }
}

/// Paired devices (public pins) and where they were last seen. Pins move
/// into replicated pairing data later (D9); until then this file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peers {
    pub pinned: Vec<String>,
    #[serde(default)]
    pub addrs: BTreeMap<String, Vec<SocketAddr>>,
}

impl Peers {
    pub fn trust(&self) -> TrustStore {
        let trust = TrustStore::new();
        self.pinned
            .iter()
            .filter_map(|h| DeviceId::from_hex(h))
            .for_each(|id| trust.pin(id));
        trust
    }

    pub fn from_trust(trust: &TrustStore, addrs: BTreeMap<String, Vec<SocketAddr>>) -> Self {
        let mut pinned: Vec<String> = trust.pinned().iter().map(DeviceId::to_hex).collect();
        pinned.sort();
        let addrs = addrs
            .into_iter()
            .filter(|(id, _)| pinned.contains(id))
            .collect();
        Peers { pinned, addrs }
    }
}

/// Writes through a temporary file and a rename, 0600.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        use std::io::Write;
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peers_and_port_round_trip_and_the_dir_is_private() {
        let dir = tempfile::tempdir().expect("dir");
        let state = StateDir::open(&dir.path().join("s")).expect("open");
        assert_eq!(state.saved_port(), None);
        state.save_port(40123).expect("port");
        assert_eq!(state.saved_port(), Some(40123));

        let trust = TrustStore::new();
        let id = DeviceId::from_hex(&"ab".repeat(32)).expect("id");
        trust.pin(id);
        let mut addrs = BTreeMap::new();
        addrs.insert(id.to_hex(), vec!["192.0.2.1:4000".parse().expect("addr")]);
        addrs.insert("cd".repeat(32), vec![]);
        let peers = Peers::from_trust(&trust, addrs);
        assert_eq!(
            peers.addrs.len(),
            1,
            "addresses of unpinned devices are dropped"
        );
        state.save_peers(&peers).expect("save");
        assert_eq!(state.load_peers(), peers);
        assert!(state.load_peers().trust().is_pinned(&id));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode(state.root()), 0o700);
            assert_eq!(mode(&state.root().join("peers.json")), 0o600);
        }
    }
}

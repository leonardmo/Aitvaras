//! Paired devices (public pins) and where they were last seen, kept in a
//! small 0600 file next to the database on every peer. Pins move into
//! replicated pairing data later (D9, #159); until then this file.

use std::collections::BTreeMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use aitvaras_mesh::{DeviceId, TrustStore};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peers {
    pub pinned: Vec<String>,
    #[serde(default)]
    pub addrs: BTreeMap<String, Vec<SocketAddr>>,
    /// What each paired device is, as it said in its first status report
    /// after pairing. Recorded once and never changed by what a device
    /// says later, so a device can't promote itself to the server.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<String, PeerRole>,
}

/// A paired device's role, recorded on this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PeerRole {
    /// The user's server: it relays other devices' chat mirrors.
    Server,
    /// Any other device: it speaks only for its own chats.
    Device,
}

impl Peers {
    /// A missing or unreadable file is an empty book.
    pub fn load(path: &Path) -> Peers {
        fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        write_atomic(path, &bytes)
    }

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
        Peers {
            pinned,
            addrs,
            roles: BTreeMap::new(),
        }
    }

    /// The pinned devices as ids, skipping entries that don't parse.
    pub fn devices(&self) -> Vec<DeviceId> {
        self.pinned
            .iter()
            .filter_map(|h| DeviceId::from_hex(h))
            .collect()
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
    fn peers_round_trip_privately_and_drop_addresses_of_unpinned_devices() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("peers.json");
        assert_eq!(Peers::load(&path), Peers::default());

        let trust = TrustStore::new();
        let id = DeviceId::from_hex(&"ab".repeat(32)).expect("id");
        trust.pin(id);
        let mut addrs = BTreeMap::new();
        addrs.insert(id.to_hex(), vec!["192.0.2.1:4000".parse().expect("addr")]);
        addrs.insert("cd".repeat(32), vec![]);
        let peers = Peers::from_trust(&trust, addrs);
        assert_eq!(peers.addrs.len(), 1);
        peers.save(&path).expect("save");
        assert_eq!(Peers::load(&path), peers);
        assert_eq!(Peers::load(&path).devices(), vec![id]);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }
}

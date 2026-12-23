//! Paired devices (public pins) and where they were last seen, kept in a
//! small 0600 file next to the database on every peer. Which keys count is
//! decided by the database (`aitvaras_store::accepted`, D9): a pin here
//! that isn't accepted there is dropped when the mesh starts.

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
        Peers { pinned, addrs }
    }

    /// The pinned devices as ids, skipping entries that don't parse.
    pub fn devices(&self) -> Vec<DeviceId> {
        self.pinned
            .iter()
            .filter_map(|h| DeviceId::from_hex(h))
            .collect()
    }
}

/// Writes through a temporary file of its own and a rename, 0600. Several
/// writers at once each succeed, and the last one counts. A power loss
/// doesn't undo it, where the file system can say when a folder is saved.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let tmp = PathBuf::from(tmp);
    let written = write_new(&tmp, bytes).and_then(|()| fs::rename(&tmp, path));
    match &written {
        Ok(()) =>
        {
            #[cfg(unix)]
            if let Some(dir) = path.parent().and_then(|dir| fs::File::open(dir).ok()) {
                let _ = dir.sync_all();
            }
        }
        Err(_) => {
            let _ = fs::remove_file(&tmp);
        }
    }
    written
}

fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server saves now and then while a pairing saves too.
    #[test]
    fn writers_at_the_same_time_all_succeed_and_leave_nothing_behind() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("peers.json");
        std::thread::scope(|scope| {
            for n in 0..8u8 {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..20 {
                        write_atomic(path, &[n; 4_096]).expect("write");
                    }
                });
            }
        });
        let bytes = fs::read(&path).expect("read");
        assert_eq!(bytes.len(), 4_096);
        assert!(bytes.iter().all(|b| *b == bytes[0]), "a mix of two");
        assert_eq!(fs::read_dir(dir.path()).expect("dir").count(), 1);
    }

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

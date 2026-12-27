//! The state directory: identity (0600 file), database and its backups,
//! paired devices, the listening port and the control socket. Nothing in
//! it is configuration a person edits; that comes from paired apps.

use std::fs;
use std::path::{Path, PathBuf};

pub use aitvaras_peer::Peers;
pub use aitvaras_peer::book::write_atomic;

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
    pub fn peers_file(&self) -> PathBuf {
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
        Peers::load(&self.peers_file())
    }

    pub fn save_peers(&self, peers: &Peers) -> std::io::Result<()> {
        peers.save(&self.peers_file())
    }
}

/// Held by the running service ([`StateDir::lock_file`]).
#[derive(Debug)]
pub struct Lock(fs::File);

impl Lock {
    /// `None` while another service has it.
    pub fn take(path: &Path) -> std::io::Result<Option<Self>> {
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Lock(file))),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(e)) => Err(e),
        }
    }
}

impl Drop for Lock {
    /// Unlocks instead of only closing the file: a program that starts at
    /// this moment holds a copy of the open file until its own code runs, and
    /// the lock with it. A quick restart would find it taken (#572).
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use aitvaras_mesh::{DeviceId, TrustStore};

    use super::*;

    /// Such as an agent started while the service stops. Here one keeps it.
    #[cfg(unix)]
    #[test]
    fn a_program_that_inherited_the_lock_does_not_keep_it() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("lock");
        let first = Lock::take(&path).expect("open").expect("free");
        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .stdin(first.0.try_clone().expect("clone"))
            .spawn()
            .expect("sleep");
        let while_held = Lock::take(&path).expect("open");
        drop(first);
        let after = Lock::take(&path).expect("open");
        child.kill().expect("kill");
        child.wait().expect("wait");
        assert!(while_held.is_none());
        assert!(after.is_some());
    }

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

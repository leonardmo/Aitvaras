//! Where the device's private key lives.
//!
//! Apps implement [`SecretStore`] over the OS secret store (Keychain, Android
//! Keystore). This crate ships an in-memory store for tests and a 0600 file
//! store for the server's volume (AGENTS.md, "Secrets").

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use zeroize::Zeroizing;

use crate::MeshError;

pub trait SecretStore: Send + Sync + fmt::Debug {
    fn load(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, MeshError>;
    fn store(&self, name: &str, value: &[u8]) -> Result<(), MeshError>;
}

fn check_name(name: &str) -> Result<(), MeshError> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(MeshError::SecretStore("invalid secret name".into()))
    }
}

#[derive(Default)]
pub struct MemorySecretStore {
    values: Mutex<HashMap<String, Zeroizing<Vec<u8>>>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl fmt::Debug for MemorySecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemorySecretStore")
    }
}

impl SecretStore for MemorySecretStore {
    fn load(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, MeshError> {
        check_name(name)?;
        let values = self
            .values
            .lock()
            .map_err(|_| MeshError::SecretStore("poisoned".into()))?;
        Ok(values.get(name).cloned())
    }

    fn store(&self, name: &str, value: &[u8]) -> Result<(), MeshError> {
        check_name(name)?;
        let mut values = self
            .values
            .lock()
            .map_err(|_| MeshError::SecretStore("poisoned".into()))?;
        values.insert(name.to_owned(), Zeroizing::new(value.to_vec()));
        Ok(())
    }
}

/// One file per secret, mode 0600, in a directory only the server's user can
/// read. Refuses to load a secret file that others can read.
#[derive(Debug, Clone)]
pub struct FileSecretStore {
    dir: PathBuf,
}

impl FileSecretStore {
    pub fn new(dir: impl AsRef<Path>) -> Self {
        Self {
            dir: dir.as_ref().to_path_buf(),
        }
    }
}

#[cfg(unix)]
impl SecretStore for FileSecretStore {
    fn load(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, MeshError> {
        use std::os::unix::fs::PermissionsExt;
        check_name(name)?;
        let path = self.dir.join(name);
        let meta = match std::fs::metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(MeshError::SecretStore(e.kind().to_string())),
        };
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(MeshError::SecretStore(
                "secret file is readable by other users".into(),
            ));
        }
        let bytes =
            std::fs::read(&path).map_err(|e| MeshError::SecretStore(e.kind().to_string()))?;
        Ok(Some(Zeroizing::new(bytes)))
    }

    fn store(&self, name: &str, value: &[u8]) -> Result<(), MeshError> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        check_name(name)?;
        let err = |e: std::io::Error| MeshError::SecretStore(e.kind().to_string());
        std::fs::create_dir_all(&self.dir).map_err(err)?;
        let tmp = self.dir.join(format!(".{name}.tmp"));
        let _ = std::fs::remove_file(&tmp);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(err)?;
        file.write_all(value).map_err(err)?;
        file.sync_all().map_err(err)?;
        std::fs::rename(&tmp, self.dir.join(name)).map_err(err)?;
        // Without this a power loss can undo the rename. Not every file
        // system can; the file is written either way.
        if let Ok(dir) = std::fs::File::open(&self.dir) {
            let _ = dir.sync_all();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_like_names() {
        let store = MemorySecretStore::new();
        assert!(store.store("../key", b"x").is_err());
        assert!(store.store("", b"x").is_err());
        assert!(store.store("Device-Key", b"x").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn file_store_is_private_and_refuses_readable_files() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let store = FileSecretStore::new(dir.path());
        assert_eq!(store.load("device-key").expect("load"), None);
        store.store("device-key", b"secret").expect("store");
        let path = dir.path().join("device-key");
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(
            store.load("device-key").expect("load").map(|v| v.to_vec()),
            Some(b"secret".to_vec())
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        assert!(store.load("device-key").is_err());
    }
}

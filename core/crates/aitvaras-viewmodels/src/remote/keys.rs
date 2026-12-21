//! The device key in the app's OS secret store (D9, D13): the Mac's
//! Keychain, Android's Keystore. The app implements [`DeviceKeyStore`]; the
//! core only asks it to load and store the identity, never logs it.

use std::sync::Arc;

use aitvaras_mesh::{MeshError, SecretStore};
use zeroize::Zeroizing;

/// The app's secret store, as UniFFI exposes it.
#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait DeviceKeyStore: Send + Sync {
    /// The secret, or `None` when there is none yet.
    fn load(&self, name: String) -> Result<Option<Vec<u8>>, KeyStoreError>;
    fn store(&self, name: String, value: Vec<u8>) -> Result<(), KeyStoreError>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
pub enum KeyStoreError {
    /// The secret store refused (locked, denied, unavailable).
    #[error("{message}")]
    Unavailable { message: String },
}

pub(crate) struct AppSecrets(pub(crate) Arc<dyn DeviceKeyStore>);

impl std::fmt::Debug for AppSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AppSecrets")
    }
}

impl SecretStore for AppSecrets {
    fn load(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, MeshError> {
        self.0
            .load(name.to_owned())
            .map(|v| v.map(Zeroizing::new))
            .map_err(|e| MeshError::SecretStore(e.to_string()))
    }

    fn store(&self, name: &str, value: &[u8]) -> Result<(), MeshError> {
        self.0
            .store(name.to_owned(), value.to_vec())
            .map_err(|e| MeshError::SecretStore(e.to_string()))
    }
}

/// MCP server secrets in the same app store as the device key (D32), so a
/// Mac app without an Apple team keeps one Keychain item and macOS asks
/// for it once per update, after the app's explanation. The store is
/// attached by `Core::connect_devices` as soon as it has read the device
/// key from that item with the user's OK. Until then (the user chose Later, or
/// cancelled macOS's question) secrets read as missing and saving one is
/// refused, so no MCP secret brings up a Keychain question nobody
/// explained.
#[derive(Default)]
pub struct DeviceSecrets {
    store: std::sync::RwLock<Option<Arc<dyn DeviceKeyStore>>>,
}

impl std::fmt::Debug for DeviceSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceSecrets")
    }
}

impl DeviceSecrets {
    pub fn new() -> Self {
        Self::default()
    }

    /// Uses `store` from now on, replacing an earlier one.
    pub fn attach(&self, store: Arc<dyn DeviceKeyStore>) {
        *self
            .store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(store);
    }

    fn store(&self) -> Option<Arc<dyn DeviceKeyStore>> {
        self.store
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn name(server: uuid::Uuid, setting: &str) -> String {
        format!("mcp/{server}/{setting}")
    }
}

impl aitvaras_tools::McpSecrets for DeviceSecrets {
    fn get(&self, server: uuid::Uuid, setting: &str) -> Option<Zeroizing<String>> {
        let bytes = Zeroizing::new(self.store()?.load(Self::name(server, setting)).ok()??);
        Some(Zeroizing::new(std::str::from_utf8(&bytes).ok()?.to_owned()))
    }

    fn save(
        &self,
        server: uuid::Uuid,
        setting: &str,
        value: &str,
    ) -> Result<(), aitvaras_tools::SecretWriteError> {
        let store = self.store().ok_or(aitvaras_tools::SecretWriteError)?;
        store
            .store(Self::name(server, setting), value.as_bytes().to_vec())
            .map_err(|_| aitvaras_tools::SecretWriteError)
    }

    fn locked(&self) -> bool {
        self.store().is_none()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use aitvaras_tools::McpSecrets;

    use super::*;

    /// An app store in memory; `refuse` answers every call like a refused
    /// Keychain read.
    #[derive(Default)]
    struct Store {
        values: Mutex<HashMap<String, Vec<u8>>>,
        refuse: bool,
    }

    impl DeviceKeyStore for Store {
        fn load(&self, name: String) -> Result<Option<Vec<u8>>, KeyStoreError> {
            if self.refuse {
                return Err(KeyStoreError::Unavailable {
                    message: "refused".into(),
                });
            }
            Ok(self.values.lock().unwrap().get(&name).cloned())
        }

        fn store(&self, name: String, value: Vec<u8>) -> Result<(), KeyStoreError> {
            if self.refuse {
                return Err(KeyStoreError::Unavailable {
                    message: "refused".into(),
                });
            }
            self.values.lock().unwrap().insert(name, value);
            Ok(())
        }
    }

    #[test]
    fn secrets_wait_for_the_app_store() {
        let secrets = DeviceSecrets::new();
        let server = uuid::Uuid::new_v4();
        assert!(secrets.locked());
        assert!(secrets.get(server, "token").is_none());
        assert!(secrets.save(server, "token", "abc").is_err());

        let store = Arc::new(Store::default());
        secrets.attach(store.clone());
        assert!(!secrets.locked());
        assert!(secrets.get(server, "token").is_none());
        secrets.save(server, "token", "abc").unwrap();
        assert_eq!(secrets.get(server, "token").unwrap().as_str(), "abc");
        // One entry in the app's store, next to the device key.
        let names: Vec<String> = store.values.lock().unwrap().keys().cloned().collect();
        assert_eq!(names, vec![format!("mcp/{server}/token")]);
        assert!(secrets.get(uuid::Uuid::new_v4(), "token").is_none());
        assert!(secrets.get(server, "other").is_none());
    }

    #[test]
    fn a_refused_store_reads_as_missing_and_refuses_saving() {
        let secrets = DeviceSecrets::new();
        secrets.attach(Arc::new(Store {
            refuse: true,
            ..Store::default()
        }));
        let server = uuid::Uuid::new_v4();
        assert!(secrets.get(server, "token").is_none());
        assert!(secrets.save(server, "token", "abc").is_err());
    }

    #[test]
    fn garbage_in_the_store_reads_as_missing() {
        let secrets = DeviceSecrets::new();
        let store = Arc::new(Store::default());
        let server = uuid::Uuid::new_v4();
        store
            .values
            .lock()
            .unwrap()
            .insert(format!("mcp/{server}/token"), vec![0xff, 0xfe]);
        secrets.attach(store);
        assert!(secrets.get(server, "token").is_none());
    }
}

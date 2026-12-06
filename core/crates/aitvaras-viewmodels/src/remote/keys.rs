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

//! Secret values of MCP server settings (environment variables, headers).
//!
//! Definitions only name a secret (`SettingValue::Secret`); the value lives
//! in the OS secret store, which the app implements this trait over. The
//! gateway reads a value only to put it into a server's environment.

use aitvaras_contain::lock;
use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;

use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
#[error("The server credential could not be saved in the device's secret store.")]
pub struct SecretWriteError;

pub trait McpSecrets: Send + Sync + fmt::Debug {
    /// The value of `setting` for `server`, or `None` while the user hasn't
    /// entered it.
    fn get(&self, server: Uuid, setting: &str) -> Option<Zeroizing<String>>;
    /// Writes a value supplied by the user. Deployments without an OS
    /// secret store refuse the operation.
    fn save(&self, _server: Uuid, _setting: &str, _value: &str) -> Result<(), SecretWriteError> {
        Err(SecretWriteError)
    }
    /// Drops the value. The app's stores can't delete, so an empty one is
    /// what's left. Nothing is written where nothing was kept.
    fn forget(&self, server: Uuid, setting: &str) -> Result<(), SecretWriteError> {
        match self.get(server, setting) {
            Some(value) if !value.is_empty() => self.save(server, setting, ""),
            None if self.locked() => Err(SecretWriteError),
            _ => Ok(()),
        }
    }
    /// True while the store may not be read yet (the user hasn't let the
    /// app open it), so callers can say that instead of "not entered".
    fn locked(&self) -> bool {
        false
    }
}

/// Secrets in memory, for tests and the demo.
#[derive(Default)]
pub struct MemorySecrets {
    values: Mutex<HashMap<(Uuid, String), Zeroizing<String>>>,
}

impl MemorySecrets {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&self, server: Uuid, setting: &str, value: &str) {
        {
            let mut values = lock(&self.values);
            values.insert(
                (server, setting.to_owned()),
                Zeroizing::new(value.to_owned()),
            );
        }
    }
}

impl MemorySecrets {
    pub fn remove(&self, server: Uuid, setting: &str) {
        {
            let mut values = lock(&self.values);
            values.remove(&(server, setting.to_owned()));
        }
    }
}

impl fmt::Debug for MemorySecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemorySecrets(…)")
    }
}

impl McpSecrets for MemorySecrets {
    fn get(&self, server: Uuid, setting: &str) -> Option<Zeroizing<String>> {
        lock(&self.values)
            .get(&(server, setting.to_owned()))
            .cloned()
    }
}

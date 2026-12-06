//! Secret values of MCP server settings (environment variables, headers).
//!
//! Definitions only name a secret (`SettingValue::Secret`); the value lives
//! in the OS secret store, which the app implements this trait over. The
//! gateway reads a value only to put it into a server's environment.

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;

use uuid::Uuid;
use zeroize::Zeroizing;

pub trait McpSecrets: Send + Sync + fmt::Debug {
    /// The value of `setting` for `server`, or `None` while the user hasn't
    /// entered it.
    fn get(&self, server: Uuid, setting: &str) -> Option<Zeroizing<String>>;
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
        if let Ok(mut values) = self.values.lock() {
            values.insert(
                (server, setting.to_owned()),
                Zeroizing::new(value.to_owned()),
            );
        }
    }
}

impl MemorySecrets {
    pub fn remove(&self, server: Uuid, setting: &str) {
        if let Ok(mut values) = self.values.lock() {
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
        self.values
            .lock()
            .ok()?
            .get(&(server, setting.to_owned()))
            .cloned()
    }
}

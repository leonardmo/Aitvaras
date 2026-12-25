//! MCP credentials in the app's device key store (D32): locked until
//! connecting devices has read the device key from it with the user's OK,
//! so no MCP server can bring up a Keychain question nobody explained.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_testkit::RecordingNotifier;
use aitvaras_tools::McpSecrets;
use aitvaras_viewmodels::{
    AgentSource, Core, CoreConfig, DeviceKeyStore, DeviceSecrets, KeyStoreError,
};

#[derive(Debug)]
struct Info;

impl PeerHost for Info {
    fn app_version(&self) -> String {
        "1.0.0".into()
    }
    fn status(&self) -> StatusReport {
        StatusReport {
            name: "Mac".into(),
            ..StatusReport::default()
        }
    }
}

/// The app's store; `refuse` answers like a refused or cancelled Keychain
/// read, and counts how often it was asked.
#[derive(Default)]
struct Keys {
    values: Mutex<HashMap<String, Vec<u8>>>,
    refuse: bool,
    asked: Mutex<u32>,
}

impl DeviceKeyStore for Keys {
    fn load(&self, name: String) -> Result<Option<Vec<u8>>, KeyStoreError> {
        *self.asked.lock().unwrap() += 1;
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

async fn open(dir: &tempfile::TempDir) -> (Arc<Core>, Arc<DeviceSecrets>) {
    let secrets = Arc::new(DeviceSecrets::new());
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.frame = Duration::from_millis(1);
    config.agents = AgentSource::Disabled;
    config.home = Some(dir.path().join("home"));
    config.device_secrets = Some(secrets.clone());
    let core = Core::open(config, RecordingNotifier::new()).await.unwrap();
    (core, secrets)
}

#[tokio::test]
async fn a_refused_store_keeps_the_secrets_locked() {
    let dir = tempfile::tempdir().unwrap();
    let (core, secrets) = open(&dir).await;
    let server = uuid::Uuid::new_v4();
    assert!(secrets.locked());
    let keys = Arc::new(Keys {
        refuse: true,
        ..Keys::default()
    });
    let result = core
        .connect_devices(
            keys.clone(),
            dir.path().join("peers.json"),
            Arc::new(Info),
            true,
        )
        .await;
    assert!(result.is_err());
    assert!(secrets.locked());
    let asked = *keys.asked.lock().unwrap();
    // Locked secrets never reach the store, so they can't ask again.
    assert!(secrets.get(server, "token").is_none());
    assert!(secrets.save(server, "token", "abc").is_err());
    assert_eq!(*keys.asked.lock().unwrap(), asked);
}

#[tokio::test]
async fn reading_the_device_key_opens_the_secrets_in_the_same_store() {
    let dir = tempfile::tempdir().unwrap();
    let (core, secrets) = open(&dir).await;
    let server = uuid::Uuid::new_v4();
    let keys = Arc::new(Keys::default());
    core.connect_devices(
        keys.clone(),
        dir.path().join("peers.json"),
        Arc::new(Info),
        true,
    )
    .await
    .unwrap();
    assert!(!secrets.locked());
    secrets.save(server, "token", "abc").unwrap();
    assert_eq!(secrets.get(server, "token").unwrap().as_str(), "abc");
    let mut names: Vec<String> = keys.values.lock().unwrap().keys().cloned().collect();
    names.sort();
    assert!(names.contains(&format!("mcp/{server}/token")), "{names:?}");
    assert!(
        names.iter().any(|n| !n.starts_with("mcp/")),
        "the device key: {names:?}"
    );
}

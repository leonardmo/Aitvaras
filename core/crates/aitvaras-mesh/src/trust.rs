use std::collections::BTreeSet;
use std::sync::{Arc, RwLock};

use crate::DeviceId;

/// The pinned devices: the only keys this device accepts.
///
/// Pins are public data (fingerprints, not secrets). Later they come from
/// the replicated pairings in the op log; for now the owner of the mesh
/// fills and persists them. Clones share the same set.
#[derive(Debug, Clone, Default)]
pub struct TrustStore {
    pinned: Arc<RwLock<BTreeSet<DeviceId>>>,
}

impl TrustStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pin(&self, id: DeviceId) {
        if let Ok(mut set) = self.pinned.write() {
            set.insert(id);
        }
    }

    /// Removes the pin. Callers that hold connections must also drop them
    /// (`QuicMesh::revoke` does).
    pub fn revoke(&self, id: &DeviceId) {
        if let Ok(mut set) = self.pinned.write() {
            set.remove(id);
        }
    }

    /// Fails closed: a poisoned lock trusts nobody.
    pub fn is_pinned(&self, id: &DeviceId) -> bool {
        self.pinned.read().map(|s| s.contains(id)).unwrap_or(false)
    }

    pub fn pinned(&self) -> Vec<DeviceId> {
        self.pinned
            .read()
            .map(|s| s.iter().copied().collect())
            .unwrap_or_default()
    }
}

use std::collections::BTreeSet;
use std::sync::{Arc, RwLock};

use crate::DeviceId;

/// The pinned devices: the only keys this device accepts.
///
/// Pins are public data (fingerprints, not secrets). Later they come from
/// the replicated pairings in the op log; for now the owner of the mesh
/// fills and persists them. Clones share the same set.
///
/// A key removed for good ([`TrustStore::remove`]) is never pinned again,
/// not even by a pairing with the right secret (D11): its device comes
/// back with a new key.
#[derive(Debug, Clone, Default)]
pub struct TrustStore {
    keys: Arc<RwLock<Keys>>,
}

#[derive(Debug, Default)]
struct Keys {
    pinned: BTreeSet<DeviceId>,
    removed: BTreeSet<DeviceId>,
}

impl TrustStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Pins `id`, unless it was removed for good.
    pub fn pin(&self, id: DeviceId) {
        if let Ok(mut keys) = self.keys.write()
            && !keys.removed.contains(&id)
        {
            keys.pinned.insert(id);
        }
    }

    /// Removes the pin. Callers that hold connections must also drop them
    /// (`QuicMesh::revoke` does).
    pub fn revoke(&self, id: &DeviceId) {
        if let Ok(mut keys) = self.keys.write() {
            keys.pinned.remove(id);
        }
    }

    /// Removes the pin for good: `id` can't be pinned again.
    pub fn remove(&self, id: &DeviceId) {
        if let Ok(mut keys) = self.keys.write() {
            keys.pinned.remove(id);
            keys.removed.insert(*id);
        }
    }

    /// Whether `id` was removed for good. A poisoned lock removes everyone.
    pub fn is_removed(&self, id: &DeviceId) -> bool {
        self.keys
            .read()
            .map(|k| k.removed.contains(id))
            .unwrap_or(true)
    }

    /// Unpins every device. Removals stay.
    pub fn unpin_all(&self) {
        if let Ok(mut keys) = self.keys.write() {
            keys.pinned.clear();
        }
    }

    /// Fails closed: a poisoned lock trusts nobody.
    pub fn is_pinned(&self, id: &DeviceId) -> bool {
        self.keys
            .read()
            .map(|k| k.pinned.contains(id))
            .unwrap_or(false)
    }

    pub fn pinned(&self) -> Vec<DeviceId> {
        self.keys
            .read()
            .map(|k| k.pinned.iter().copied().collect())
            .unwrap_or_default()
    }
}

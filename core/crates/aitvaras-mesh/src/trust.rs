use std::collections::BTreeSet;
use std::sync::{Arc, RwLock};

use crate::DeviceId;

/// The pinned devices: the only keys this device accepts.
///
/// Pins are public data (fingerprints, not secrets). The owner of the mesh
/// fills and persists them. Clones share the same set.
///
/// A pairing alone doesn't have to pin: after [`TrustStore::hold_pairings`]
/// a key that paired only *waits* (D9). It may connect, so it can ask
/// whether the user let it in, but it isn't pinned until the owner calls
/// [`TrustStore::pin`]. Whoever answers messages must check for it.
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
    /// Paired, and not let in yet.
    waiting: BTreeSet<DeviceId>,
    hold: bool,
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
            keys.waiting.remove(&id);
            keys.pinned.insert(id);
        }
    }

    /// From now on a pairing lets a key wait instead of pinning it.
    pub fn hold_pairings(&self) {
        if let Ok(mut keys) = self.keys.write() {
            keys.hold = true;
        }
    }

    /// `id` proved the pairing secret: pins it, or lets it wait.
    pub(crate) fn paired(&self, id: DeviceId) {
        if self.keys.read().is_ok_and(|keys| keys.hold) {
            self.wait(id);
        } else {
            self.pin(id);
        }
    }

    /// Lets `id` connect without pinning it. Nothing changes for a pinned
    /// key or one removed for good.
    pub fn wait(&self, id: DeviceId) {
        if let Ok(mut keys) = self.keys.write()
            && !keys.removed.contains(&id)
            && !keys.pinned.contains(&id)
        {
            keys.waiting.insert(id);
        }
    }

    pub fn waiting(&self) -> Vec<DeviceId> {
        self.keys
            .read()
            .map(|k| k.waiting.iter().copied().collect())
            .unwrap_or_default()
    }

    pub fn is_waiting(&self, id: &DeviceId) -> bool {
        self.keys
            .read()
            .map(|k| k.waiting.contains(id))
            .unwrap_or(false)
    }

    /// Whether `id` may have a connection: pinned, or waiting. Fails
    /// closed like [`TrustStore::is_pinned`].
    pub(crate) fn may_connect(&self, id: &DeviceId) -> bool {
        self.keys
            .read()
            .map(|k| k.pinned.contains(id) || k.waiting.contains(id))
            .unwrap_or(false)
    }

    /// Removes the pin. Callers that hold connections must also drop them
    /// (`QuicMesh::revoke` does).
    pub fn revoke(&self, id: &DeviceId) {
        if let Ok(mut keys) = self.keys.write() {
            keys.pinned.remove(id);
            keys.waiting.remove(id);
        }
    }

    /// Removes the pin for good: `id` can't be pinned again.
    pub fn remove(&self, id: &DeviceId) {
        if let Ok(mut keys) = self.keys.write() {
            keys.pinned.remove(id);
            keys.waiting.remove(id);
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
            keys.waiting.clear();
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

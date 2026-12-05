use std::collections::HashMap;
use std::sync::Mutex;

use tokio::time::Instant;

use crate::{DeviceId, MeshError, OFFLINE_BACKOFF};

/// Remembers devices that just failed, so the next calls fail at once
/// instead of waiting for another connect timeout.
#[derive(Debug, Default)]
pub(crate) struct OfflineTracker {
    failed: Mutex<HashMap<DeviceId, (Instant, MeshError)>>,
}

impl OfflineTracker {
    pub(crate) fn check(&self, id: &DeviceId) -> Result<(), MeshError> {
        let Ok(mut map) = self.failed.lock() else {
            return Ok(());
        };
        match map.get(id) {
            Some((until, err)) if Instant::now() < *until => Err(err.clone()),
            Some(_) => {
                map.remove(id);
                Ok(())
            }
            None => Ok(()),
        }
    }

    pub(crate) fn mark_failed(&self, id: DeviceId, err: MeshError) {
        if let Ok(mut map) = self.failed.lock() {
            map.insert(id, (Instant::now() + OFFLINE_BACKOFF, err));
        }
    }

    /// The device reached us (or we reached it): it's online again.
    pub(crate) fn clear(&self, id: &DeviceId) {
        if let Ok(mut map) = self.failed.lock() {
            map.remove(id);
        }
    }
}

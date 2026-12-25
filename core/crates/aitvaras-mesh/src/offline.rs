use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use tokio::time::Instant;

use crate::{DeviceId, MeshError, OFFLINE_BACKOFF, OFFLINE_BACKOFF_FIRST};

/// Remembers devices that just failed, so the next calls fail at once
/// instead of waiting for another connect timeout. The first time only
/// briefly, then twice as long each time.
#[derive(Debug, Default)]
pub(crate) struct OfflineTracker {
    failed: Mutex<HashMap<DeviceId, Failed>>,
}

#[derive(Debug)]
struct Failed {
    until: Instant,
    /// How long this one lasts; the next is twice as long.
    pause: Duration,
    error: MeshError,
}

impl OfflineTracker {
    pub(crate) fn check(&self, id: &DeviceId) -> Result<(), MeshError> {
        let Ok(map) = self.failed.lock() else {
            return Ok(());
        };
        // One that is over stays, so the next failure counts on.
        match map.get(id) {
            Some(failed) if Instant::now() < failed.until => Err(failed.error.clone()),
            _ => Ok(()),
        }
    }

    pub(crate) fn mark_failed(&self, id: DeviceId, error: MeshError) {
        if let Ok(mut map) = self.failed.lock() {
            let pause = map.get(&id).map_or(OFFLINE_BACKOFF_FIRST, |failed| {
                (failed.pause * 2).min(OFFLINE_BACKOFF)
            });
            let until = Instant::now() + pause;
            map.insert(
                id,
                Failed {
                    until,
                    pause,
                    error,
                },
            );
        }
    }

    /// The device reached us (or we reached it): it's online again.
    pub(crate) fn clear(&self, id: &DeviceId) {
        if let Ok(mut map) = self.failed.lock() {
            map.remove(id);
        }
    }

    /// This device woke up or changed networks: what failed before says
    /// nothing about now.
    pub(crate) fn clear_all(&self) {
        if let Ok(mut map) = self.failed.lock() {
            map.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn the_pause_doubles_up_to_its_limit_and_starts_over_once_reached() {
        let offline = OfflineTracker::default();
        let id = crate::DeviceIdentity::generate().expect("identity").id();
        let pause = async || {
            offline.mark_failed(id, MeshError::Offline(id));
            let started = Instant::now();
            while offline.check(&id).is_err() {
                tokio::time::advance(Duration::from_millis(100)).await;
            }
            started.elapsed().as_secs()
        };
        let mut pauses = Vec::new();
        for _ in 0..6 {
            pauses.push(pause().await);
        }
        assert_eq!(pauses, [1, 2, 4, 8, 10, 10]);
        offline.clear(&id);
        assert_eq!(pause().await, 1);
    }
}

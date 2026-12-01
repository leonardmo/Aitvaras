//! Ordering for the replicated operation log (D8).
//!
//! Every replicated operation carries a [`Timestamp`] from a hybrid logical
//! clock: physical time in milliseconds, a counter for events within the same
//! millisecond, and the author device as a final tie-breaker. Timestamps are
//! totally ordered, never go backwards on one device, and are always greater
//! than every timestamp a device has seen from its peers. That makes the merge
//! of the log deterministic: the same operations in any order sort the same
//! way on every device.
//!
//! Physical time comes in through [`PhysicalClock`], so tests run on a
//! simulated clock (docs/TESTING.md, principle 2).

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

/// Identifies the device that authored a timestamp. 128 bits, so a device key
/// fingerprint or a UUID fits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceId(pub u128);

/// A hybrid-logical-clock timestamp.
///
/// The derived ordering compares `wall_ms`, then `counter`, then `device`, in
/// field order. Don't reorder the fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp {
    /// Milliseconds since the Unix epoch, never behind the physical clock
    /// that produced it.
    pub wall_ms: u64,
    /// Orders events that share `wall_ms`.
    pub counter: u32,
    /// The authoring device; makes timestamps from different devices unique.
    pub device: DeviceId,
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}.{}@{:032x}",
            self.wall_ms, self.counter, self.device.0
        )
    }
}

/// Source of physical time in milliseconds since the Unix epoch.
pub trait PhysicalClock {
    fn now_ms(&self) -> u64;
}

/// The operating system's wall clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl PhysicalClock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
            })
    }
}

/// Why the clock refused to produce or accept a timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockError {
    /// A remote timestamp is further ahead of local physical time than the
    /// allowed drift. Accepting it would drag this device's clock forward.
    RemoteTooFarAhead {
        remote_wall_ms: u64,
        local_now_ms: u64,
    },
    /// More events than the counter can hold within one millisecond, or the
    /// wall clock is at its maximum.
    Exhausted,
}

impl fmt::Display for ClockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RemoteTooFarAhead {
                remote_wall_ms,
                local_now_ms,
            } => write!(
                f,
                "remote timestamp {remote_wall_ms} ms is too far ahead of local time {local_now_ms} ms"
            ),
            Self::Exhausted => write!(f, "hybrid logical clock exhausted"),
        }
    }
}

impl std::error::Error for ClockError {}

/// A hybrid logical clock for one device.
#[derive(Debug)]
pub struct HybridClock<C> {
    physical: C,
    device: DeviceId,
    last: Option<Timestamp>,
    max_drift_ms: u64,
}

impl<C: PhysicalClock> HybridClock<C> {
    /// Default tolerance for peers whose clocks run ahead: one minute.
    pub const DEFAULT_MAX_DRIFT_MS: u64 = 60_000;

    pub fn new(physical: C, device: DeviceId) -> Self {
        Self {
            physical,
            device,
            last: None,
            max_drift_ms: Self::DEFAULT_MAX_DRIFT_MS,
        }
    }

    /// Changes how far ahead of local time a remote timestamp may be.
    #[must_use]
    pub fn with_max_drift_ms(mut self, max_drift_ms: u64) -> Self {
        self.max_drift_ms = max_drift_ms;
        self
    }

    /// Restores a clock after restart. `last` is the newest timestamp this
    /// device issued or observed, so the clock never goes backwards across
    /// restarts even if the physical clock did.
    #[must_use]
    pub fn resuming_from(mut self, last: Timestamp) -> Self {
        self.last = Some(last);
        self
    }

    /// The newest timestamp issued or observed so far.
    pub fn last(&self) -> Option<Timestamp> {
        self.last
    }

    /// A timestamp for a new local event, greater than every earlier one.
    pub fn now(&mut self) -> Result<Timestamp, ClockError> {
        let physical = self.physical.now_ms();
        let next = match self.last {
            Some(last) if last.wall_ms >= physical => advance(last.wall_ms, last.counter)?,
            _ => (physical, 0),
        };
        Ok(self.issue(next))
    }

    /// Merges a timestamp received from a peer and returns one for the
    /// receive event: greater than both the remote timestamp and everything
    /// this device issued before.
    pub fn observe(&mut self, remote: Timestamp) -> Result<Timestamp, ClockError> {
        let physical = self.physical.now_ms();
        if remote.wall_ms > physical.saturating_add(self.max_drift_ms) {
            return Err(ClockError::RemoteTooFarAhead {
                remote_wall_ms: remote.wall_ms,
                local_now_ms: physical,
            });
        }
        let (last_wall, last_counter) = self.last.map_or((0, 0), |t| (t.wall_ms, t.counter));
        let wall = physical.max(last_wall).max(remote.wall_ms);
        let next = if wall == physical && wall > last_wall && wall > remote.wall_ms {
            (wall, 0)
        } else {
            let mut counter = None;
            if wall == last_wall && self.last.is_some() {
                counter = Some(last_counter);
            }
            if wall == remote.wall_ms {
                counter = Some(counter.map_or(remote.counter, |c| c.max(remote.counter)));
            }
            match counter {
                Some(counter) => advance(wall, counter)?,
                None => (wall, 0),
            }
        };
        Ok(self.issue(next))
    }

    fn issue(&mut self, (wall_ms, counter): (u64, u32)) -> Timestamp {
        let timestamp = Timestamp {
            wall_ms,
            counter,
            device: self.device,
        };
        self.last = Some(timestamp);
        timestamp
    }
}

/// The next (wall, counter) after `(wall, counter)` within the same
/// millisecond, rolling into the next millisecond when the counter is full.
fn advance(wall: u64, counter: u32) -> Result<(u64, u32), ClockError> {
    match counter.checked_add(1) {
        Some(next) => Ok((wall, next)),
        None => wall
            .checked_add(1)
            .map(|wall| (wall, 0))
            .ok_or(ClockError::Exhausted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct FixedClock(Cell<u64>);

    impl PhysicalClock for &FixedClock {
        fn now_ms(&self) -> u64 {
            self.0.get()
        }
    }

    const A: DeviceId = DeviceId(1);

    #[test]
    fn same_millisecond_increments_the_counter() {
        let time = FixedClock(Cell::new(1_000));
        let mut clock = HybridClock::new(&time, A);
        let first = clock.now().unwrap();
        let second = clock.now().unwrap();
        assert_eq!((first.wall_ms, first.counter), (1_000, 0));
        assert_eq!((second.wall_ms, second.counter), (1_000, 1));
    }

    #[test]
    fn physical_clock_going_backwards_does_not_reorder_events() {
        let time = FixedClock(Cell::new(5_000));
        let mut clock = HybridClock::new(&time, A);
        let before = clock.now().unwrap();
        time.0.set(4_000);
        let after = clock.now().unwrap();
        assert!(after > before);
        assert_eq!(after.wall_ms, 5_000);
    }

    #[test]
    fn restart_resumes_after_the_last_timestamp() {
        let time = FixedClock(Cell::new(1_000));
        let saved = Timestamp {
            wall_ms: 9_000,
            counter: 3,
            device: A,
        };
        let mut clock = HybridClock::new(&time, A).resuming_from(saved);
        assert!(clock.now().unwrap() > saved);
    }

    #[test]
    fn remote_far_in_the_future_is_rejected_and_leaves_the_clock_unchanged() {
        let time = FixedClock(Cell::new(1_000));
        let mut clock = HybridClock::new(&time, A).with_max_drift_ms(100);
        let local = clock.now().unwrap();
        let remote = Timestamp {
            wall_ms: 2_000,
            counter: 0,
            device: DeviceId(2),
        };
        assert_eq!(
            clock.observe(remote),
            Err(ClockError::RemoteTooFarAhead {
                remote_wall_ms: 2_000,
                local_now_ms: 1_000
            })
        );
        assert_eq!(clock.last(), Some(local));
    }

    #[test]
    fn full_counter_rolls_into_the_next_millisecond() {
        let time = FixedClock(Cell::new(1_000));
        let full = Timestamp {
            wall_ms: 1_000,
            counter: u32::MAX,
            device: A,
        };
        let mut clock = HybridClock::new(&time, A).resuming_from(full);
        let next = clock.now().unwrap();
        assert_eq!((next.wall_ms, next.counter), (1_001, 0));
    }

    #[test]
    fn exhausted_clock_reports_an_error() {
        let time = FixedClock(Cell::new(u64::MAX));
        let end = Timestamp {
            wall_ms: u64::MAX,
            counter: u32::MAX,
            device: A,
        };
        let mut clock = HybridClock::new(&time, A).resuming_from(end);
        assert_eq!(clock.now(), Err(ClockError::Exhausted));
    }
}

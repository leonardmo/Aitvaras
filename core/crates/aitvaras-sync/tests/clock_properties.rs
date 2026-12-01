//! Property tests for the hybrid logical clock. PR runs use proptest's default
//! case count; the weekly workflow raises it with `PROPTEST_CASES`.

use std::cell::Cell;

use aitvaras_sync::{DeviceId, HybridClock, PhysicalClock, Timestamp};
use proptest::prelude::*;

struct SimClock(Cell<u64>);

impl PhysicalClock for &SimClock {
    fn now_ms(&self) -> u64 {
        self.0.get()
    }
}

#[derive(Clone, Debug)]
enum Step {
    /// Physical time moves by this many ms (may go backwards).
    Tick(i32),
    /// A local event.
    Local,
    /// A message from a peer, offset from local physical time.
    Receive {
        offset_ms: i32,
        counter: u32,
        device: u128,
    },
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        (-50i32..200).prop_map(Step::Tick),
        Just(Step::Local),
        (-5_000i32..5_000, 0u32..10, 2u128..6).prop_map(|(offset_ms, counter, device)| {
            Step::Receive {
                offset_ms,
                counter,
                device,
            }
        }),
    ]
}

fn shifted(base: u64, by: i32) -> u64 {
    if by >= 0 {
        base.saturating_add(u64::from(by.unsigned_abs()))
    } else {
        base.saturating_sub(u64::from(by.unsigned_abs()))
    }
}

proptest! {
    /// Every timestamp a device issues is greater than all earlier ones, and
    /// every receive event is greater than the message it received, whatever
    /// physical time does.
    #[test]
    fn timestamps_only_move_forward(start in 1_000_000u64..2_000_000, steps in prop::collection::vec(step(), 1..200)) {
        let time = SimClock(Cell::new(start));
        let mut clock = HybridClock::new(&time, DeviceId(1)).with_max_drift_ms(10_000);
        let mut previous: Option<Timestamp> = None;
        for step in steps {
            let issued = match step {
                Step::Tick(by) => {
                    time.0.set(shifted(time.0.get(), by));
                    continue;
                }
                Step::Local => clock.now().unwrap(),
                Step::Receive { offset_ms, counter, device } => {
                    let remote = Timestamp {
                        wall_ms: shifted(time.0.get(), offset_ms),
                        counter,
                        device: DeviceId(device),
                    };
                    let received = clock.observe(remote).unwrap();
                    prop_assert!(received > remote, "{received} not after remote {remote}");
                    received
                }
            };
            if let Some(previous) = previous {
                prop_assert!(issued > previous, "{issued} not after {previous}");
            }
            prop_assert!(issued.wall_ms >= time.0.get(), "{issued} behind physical time");
            previous = Some(issued);
        }
    }

    /// Two devices exchanging messages in any interleaving never issue the
    /// same timestamp, so sorting by timestamp is a total order of the log.
    #[test]
    fn two_devices_never_collide(order in prop::collection::vec(any::<bool>(), 1..100)) {
        let time = SimClock(Cell::new(1_000));
        let mut a = HybridClock::new(&time, DeviceId(1));
        let mut b = HybridClock::new(&time, DeviceId(2));
        let mut seen = std::collections::BTreeSet::new();
        for from_a in order {
            let (sender, receiver) = if from_a { (&mut a, &mut b) } else { (&mut b, &mut a) };
            let sent = sender.now().unwrap();
            let received = receiver.observe(sent).unwrap();
            prop_assert!(seen.insert(sent));
            prop_assert!(seen.insert(received));
        }
    }
}

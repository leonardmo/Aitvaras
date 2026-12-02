//! Random sequences of new entries and window moves. After every step the
//! app's copy, built only from patches, equals the window read fresh from
//! the database, and a fresh subscription agrees with it.
#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_viewmodels::{ActivityPatch, WindowRequest};
use common::{ActivityMirror, open, read_log};
use proptest::prelude::*;

#[derive(Clone, Debug)]
enum Step {
    Append(u32),
    Tail(u32),
    Around { seq: u64, before: u32, after: u32 },
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => (1u32..40).prop_map(Step::Append),
        1 => (0u32..60).prop_map(Step::Tail),
        2 => (0u64..260, 0u32..30, 0u32..30)
            .prop_map(|(seq, before, after)| Step::Around { seq, before, after }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    #[test]
    fn the_mirror_always_equals_the_window(steps in prop::collection::vec(step(), 1..14)) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let h = open().await;
            let mirror = ActivityMirror::new();
            let mut request = WindowRequest::Tail { rows: 20 };
            let sub = h.core.subscribe_activity(request, mirror.clone());
            let mut total = 0u64;
            // An empty mirror already "matches" an empty log; start from the
            // core's first batch.
            mirror.deliveries.until(|| mirror.deliveries.count() >= 1).await;

            for step in steps {
                let seen = mirror.patches().len();
                match step {
                    Step::Append(n) => {
                        h.core.seed_demo(n).await.unwrap();
                        total += u64::from(n);
                    }
                    Step::Tail(rows) => request = WindowRequest::Tail { rows },
                    Step::Around { seq, before, after } => {
                        request = WindowRequest::Around { seq, before, after };
                    }
                }
                if !matches!(step, Step::Append(_)) {
                    sub.set_window(request);
                }
                let range = request.range(total);
                let expected = range
                    .map(|(first, last)| read_log(&h, first, last).1)
                    .unwrap_or_default();
                let newer = range.map_or(0, |(_, last)| total - last);
                mirror
                    .deliveries
                    .until(|| {
                        let w = mirror.window();
                        w.total == total && w.seqs() == expected && w.newer == newer
                    })
                    .await;

                // Appends never move a window that's scrolled back.
                if matches!(step, Step::Append(_))
                    && matches!(request, WindowRequest::Around { .. })
                {
                    let moved = mirror.patches()[seen..].iter().any(|p| {
                        matches!(
                            p,
                            ActivityPatch::Prepend { .. }
                                | ActivityPatch::TrimFront { .. }
                                | ActivityPatch::Reset { .. }
                        )
                    });
                    assert!(!moved, "{:?}", &mirror.patches()[seen..]);
                }
                // Following: the newest entry is always the last row.
                if matches!(request, WindowRequest::Tail { .. }) && total > 0 {
                    assert_eq!(mirror.window().rows.last().map(|r| r.seq), Some(total));
                }
            }

            // Full rows (not only seqs) agree with a fresh subscription.
            let fresh = ActivityMirror::new();
            let _fresh_sub = h.core.subscribe_activity(request, fresh.clone());
            fresh.deliveries.until(|| fresh.deliveries.count() >= 1).await;
            assert_eq!(fresh.window(), mirror.window());
            sub.close().await;
        });
    }
}

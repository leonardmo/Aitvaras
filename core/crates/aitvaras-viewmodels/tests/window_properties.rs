//! Random sequences of new entries and window moves. After every step the
//! app's copy, built only from patches, equals the window read fresh from
//! the database, and a fresh subscription agrees with it.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use aitvaras_testkit::ManualClock;
use aitvaras_viewmodels::{ActivityPatch, Core, CoreError, WindowRequest};
use common::{ActivityMirror, open_with_clock, read_log};
use proptest::prelude::*;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

#[derive(Clone, Debug)]
enum Step {
    Append(u32),
    Clear(u32),
    Tail(u32),
    Around { seq: u64, before: u32, after: u32 },
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => (1u32..40).prop_map(Step::Append),
        2 => (1u32..4).prop_map(Step::Clear),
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
            let clock = ManualClock::new();
            let h = open_with_clock(Duration::from_millis(1), clock.clone()).await;
            let mirror = ActivityMirror::new();
            let mut request = WindowRequest::Tail { rows: 20 };
            let sub = h.core.subscribe_activity(request, mirror.clone());
            let mut last_seq = 0u64;
            // Whether the core has surely applied the last window move. A
            // move that changes nothing on screen sends nothing, so it can
            // still be waiting when the next step starts. At most one update
            // still runs with the old window, so after two batches it's done.
            let mut move_applied = true;
            let mut batches_at_move = 0;
            // An empty mirror already "matches" an empty log; start from the
            // core's first batch.
            mirror.deliveries.until(|| mirror.deliveries.count() >= 1).await;

            for step in steps {
                let seen = mirror.patches().len();
                match step {
                    Step::Append(n) => {
                        h.core.seed_demo(n).await.unwrap();
                        last_seq += u64::from(n);
                    }
                    Step::Clear(days) => {
                        clock.advance_ms(86_400_000);
                        let (card, clear) = request_clear(&h.core, days).await;
                        h.core.approve(&card, false).await.unwrap();
                        assert!(clear.await.unwrap().unwrap().is_some());
                        last_seq += 1;
                    }
                    Step::Tail(rows) => request = WindowRequest::Tail { rows },
                    Step::Around { seq, before, after } => {
                        request = WindowRequest::Around { seq, before, after };
                    }
                }
                if matches!(step, Step::Tail(_) | Step::Around { .. }) {
                    sub.set_window(request);
                }
                let (total, seqs) = read_log(&h, 1, last_seq);
                assert_eq!(total as usize, seqs.len());
                let (expected, newer) = match request {
                    WindowRequest::Tail { rows } => {
                        (seqs[seqs.len().saturating_sub(rows.max(1) as usize)..].to_vec(), 0)
                    }
                    WindowRequest::Around { seq, before, after } => {
                        let found = seqs.partition_point(|retained| *retained < seq.max(1));
                        let center = if found == seqs.len() {
                            seqs.len() + seq.saturating_sub(last_seq).saturating_sub(1) as usize
                        } else {
                            found
                        };
                        let first = center.saturating_sub(before as usize);
                        let end = (center + after as usize + 1).min(seqs.len());
                        if first < end {
                            (seqs[first..end].to_vec(), (seqs.len() - end) as u64)
                        } else {
                            (Vec::new(), 0)
                        }
                    }
                };
                mirror
                    .deliveries
                    .until(|| {
                        let w = mirror.window();
                        w.total == total && w.seqs() == expected && w.newer == newer
                    })
                    .await;
                if matches!(step, Step::Tail(_) | Step::Around { .. }) {
                    move_applied = mirror.patches().len() > seen;
                    batches_at_move = mirror.deliveries.count();
                }

                if matches!(step, Step::Clear(_)) {
                    let fresh = ActivityMirror::new();
                    let fresh_sub = h.core.subscribe_activity(request, fresh.clone());
                    fresh.deliveries.until(|| fresh.deliveries.count() >= 1).await;
                    assert_eq!(fresh.window(), mirror.window());
                    fresh_sub.close().await;
                }

                // Appends never move a window that's scrolled back. A move
                // still waiting may reset it during the append.
                if matches!(step, Step::Append(_))
                    && move_applied
                    && last_seq == total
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
                move_applied |= mirror.deliveries.count() >= batches_at_move + 2;
                // Following: the newest entry is always the last row.
                if matches!(request, WindowRequest::Tail { .. }) && total > 0 {
                    assert_eq!(mirror.window().rows.last().map(|r| r.seq), Some(last_seq));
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

async fn request_clear(
    core: &Arc<Core>,
    days: u32,
) -> (String, JoinHandle<Result<Option<u64>, CoreError>>) {
    let core = core.clone();
    let (send, receive) = oneshot::channel();
    let clear = tokio::spawn(async move {
        core.clear_activity(days, |card, _| {
            let _ = send.send(card);
        })
        .await
    });
    let card = tokio::time::timeout(Duration::from_secs(5), receive)
        .await
        .unwrap()
        .unwrap();
    (card, clear)
}

#[tokio::test]
async fn clearing_an_interior_entry_requires_its_own_one_time_approval() {
    const DAY: u64 = 86_400_000;
    let clock = ManualClock::new();
    let h = open_with_clock(Duration::from_millis(1), clock.clone()).await;
    for time in [3 * DAY, DAY, 3 * DAY] {
        clock.set_ms(time);
        h.core.seed_demo(1).await.unwrap();
    }
    let request = WindowRequest::Around {
        seq: 3,
        before: 2,
        after: 0,
    };
    let mirror = ActivityMirror::new();
    let _window = h.core.subscribe_activity(request, mirror.clone());
    mirror
        .deliveries
        .until(|| mirror.window().seqs() == [1, 2, 3])
        .await;

    let (denied, clear) = request_clear(&h.core, 1).await;
    assert_eq!(read_log(&h, 1, 10).1, [1, 2, 3]);
    assert!(matches!(
        h.core.approve(&denied, true).await,
        Err(CoreError::Invalid { .. })
    ));
    h.core.deny(&denied, None).await.unwrap();
    assert_eq!(clear.await.unwrap().unwrap(), None);

    let (approved, clear) = request_clear(&h.core, 1).await;
    assert!(matches!(
        h.core.approve(&denied, false).await,
        Err(CoreError::AlreadyDecided { .. })
    ));
    assert_eq!(read_log(&h, 1, 10).1, [1, 2, 3, 4]);
    // If writing the decision fails, the same card remains retryable.
    let conn = rusqlite::Connection::open(h.dir.path().join("core.sqlite")).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER reject_decision BEFORE UPDATE ON approvals
         BEGIN SELECT RAISE(ABORT, 'forced failure'); END;",
    )
    .unwrap();
    assert!(matches!(
        h.core.approve(&approved, false).await,
        Err(CoreError::Storage { .. })
    ));
    assert_eq!(read_log(&h, 1, 10).1, [1, 2, 3, 4]);
    conn.execute("DROP TRIGGER reject_decision", []).unwrap();
    h.core.approve(&approved, false).await.unwrap();
    assert_eq!(clear.await.unwrap().unwrap(), Some(1));
    assert!(matches!(
        h.core.approve(&approved, false).await,
        Err(CoreError::AlreadyDecided { .. })
    ));

    mirror
        .deliveries
        .until(|| mirror.window().seqs() == [1, 3])
        .await;
    assert_eq!(mirror.window().total, 4);
    assert_eq!(mirror.window().newer, 2);
    let search = h.core.search_activity("cleared".into(), 20).await.unwrap();
    assert_eq!(search.total, 1);
    assert_eq!(search.hits[0].seq, 5);
}

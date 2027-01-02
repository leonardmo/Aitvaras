//! The FFI object used the way Swift uses it: from plain threads with no
//! Tokio runtime around, async methods awaited on a foreign executor, and
//! listeners called from core threads.
#![allow(clippy::unwrap_used)]

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_ffi::{AitvarasCore, CoreOptions, NotificationRequest, NotificationSink};
use aitvaras_viewmodels::{
    ActivityListener, ActivityPatch, ApprovalsListener, ApprovalsPatch, CoreError, DemoAction,
    OpenError, WindowRequest,
};

const WAIT: Duration = Duration::from_secs(10);

/// A different executor from the core's, like Swift's.
fn wait<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

struct Sink(Mutex<Sender<NotificationRequest>>);
impl NotificationSink for Sink {
    fn take_down(&self, _: String) {}
    fn post(&self, notification: NotificationRequest) {
        self.0.lock().unwrap().send(notification).unwrap();
    }
}

struct Cards(Mutex<Sender<Vec<ApprovalsPatch>>>);
impl ApprovalsListener for Cards {
    fn on_patches(&self, patches: Vec<ApprovalsPatch>) {
        let _ = self.0.lock().unwrap().send(patches);
    }
}

struct Log(Mutex<Sender<Vec<ActivityPatch>>>);
impl ActivityListener for Log {
    fn on_patches(&self, patches: Vec<ActivityPatch>) {
        let _ = self.0.lock().unwrap().send(patches);
    }
}

fn open(dir: &tempfile::TempDir) -> (Arc<AitvarasCore>, Receiver<NotificationRequest>) {
    let (sender, notifications) = channel();
    let core = AitvarasCore::open(
        CoreOptions {
            db_path: dir.path().join("core.sqlite").display().to_string(),
            frame_ms: Some(1),
            agents_enabled: false,
            speech_engine: None,
        },
        Arc::new(Sink(Mutex::new(sender))),
    )
    .unwrap();
    (core, notifications)
}

#[test]
fn a_card_round_trip_from_a_foreign_thread() {
    let dir = tempfile::tempdir().unwrap();
    let (core, notifications) = open(&dir);

    let (sender, cards) = channel();
    let cards_sub = core.subscribe_approvals(Arc::new(Cards(Mutex::new(sender))));
    let (sender, log) = channel();
    let log_sub = core.subscribe_activity(
        WindowRequest::Tail { rows: 10 },
        Arc::new(Log(Mutex::new(sender))),
    );
    assert!(matches!(
        cards.recv_timeout(WAIT).unwrap().as_slice(),
        [ApprovalsPatch::Reset { cards }] if cards.is_empty()
    ));
    log.recv_timeout(WAIT).unwrap();

    core.run_demo(DemoAction::WriteNote, None).unwrap();
    let card = match cards.recv_timeout(WAIT).unwrap().as_slice() {
        [ApprovalsPatch::Insert { card, .. }] => card.clone(),
        other => panic!("{other:?}"),
    };
    let posted = notifications.recv_timeout(WAIT).unwrap();
    assert!(posted.needs_you);
    assert_eq!(posted.id, card.id);

    wait(core.approve(card.id.clone(), false)).unwrap();
    assert!(matches!(
        cards.recv_timeout(WAIT).unwrap().as_slice(),
        [ApprovalsPatch::Remove { index: 0 }]
    ));
    let appended = log.recv_timeout(WAIT).unwrap();
    assert!(
        appended
            .iter()
            .any(|p| matches!(p, ActivityPatch::Append { rows } if rows.len() == 1))
    );

    // Errors cross as values.
    assert!(matches!(
        wait(core.approve(card.id, false)),
        Err(CoreError::AlreadyDecided { .. })
    ));

    log_sub.set_window(WindowRequest::Around {
        seq: 1,
        before: 0,
        after: 0,
    });
    wait(log_sub.close());
    wait(log_sub.close()); // twice is fine
    log_sub.set_window(WindowRequest::Tail { rows: 1 }); // after close: ignored
    wait(cards_sub.close());

    // Dropped on this (the "main") thread: must neither block nor panic.
    drop(core);
}

#[test]
fn dropping_everything_without_closing() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _notifications) = open(&dir);
    let (sender, log) = channel();
    let sub = core.subscribe_activity(
        WindowRequest::Tail { rows: 10 },
        Arc::new(Log(Mutex::new(sender))),
    );
    wait(core.seed_demo(50)).unwrap();
    log.recv_timeout(WAIT).unwrap();
    // The core goes first while a subscription still holds the runtime.
    drop(core);
    drop(sub);
}

#[test]
fn opening_a_missing_folder_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (sender, _notifications) = channel();
    let result = AitvarasCore::open(
        CoreOptions {
            db_path: dir
                .path()
                .join("missing")
                .join("core.sqlite")
                .display()
                .to_string(),
            frame_ms: None,
            agents_enabled: false,
            speech_engine: None,
        },
        Arc::new(Sink(Mutex::new(sender))),
    );
    assert!(matches!(result, Err(OpenError::Failed { .. })));
}

#[test]
fn a_second_copy_is_refused_until_the_first_shuts_down() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _notifications) = open(&dir);
    let again = || {
        let (sender, _notifications) = channel();
        AitvarasCore::open(
            CoreOptions {
                db_path: dir.path().join("core.sqlite").display().to_string(),
                frame_ms: None,
                agents_enabled: false,
                speech_engine: None,
            },
            Arc::new(Sink(Mutex::new(sender))),
        )
    };
    assert!(matches!(again(), Err(OpenError::AlreadyRunning { .. })));
    // The object may still be held somewhere; shutting down is enough.
    wait(core.shutdown());
    again().unwrap();
}

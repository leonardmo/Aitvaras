//! One task per subscribed screen: load, then patch on every relevant change,
//! at most once per frame.

use std::sync::Arc;
use std::time::Duration;

use aitvaras_store::{Change, Store, StoreError};
use tokio::runtime::Handle;
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::activity::WindowRequest;
use crate::metrics::Metrics;

/// A screen: how to compute its state and the patches from the last state.
pub(crate) trait Screen: Send + 'static {
    type Request: Clone + Send + Sync + 'static;
    type State: Send + 'static;
    type Patch: Send + 'static;

    /// Whether a change can affect this screen.
    fn cares(&self, change: Change) -> bool;

    /// The new state and the patches from `previous` (a `Reset` when there
    /// is none). `changes` are those since the previous update. Blocking:
    /// runs on the blocking pool.
    fn update(
        &mut self,
        store: &Store,
        request: &Self::Request,
        previous: Option<&Self::State>,
        changes: &[Change],
    ) -> Result<(Self::State, Vec<Self::Patch>), StoreError>;

    /// Hands a batch to the app's listener.
    fn deliver(&self, patches: Vec<Self::Patch>);
}

/// A live screen subscription. Dropping it stops updates; [`close`] also
/// waits until no further listener call can happen.
///
/// [`close`]: Subscription::close
#[derive(Debug)]
pub struct Subscription {
    task: Option<JoinHandle<()>>,
}

impl Subscription {
    pub(crate) fn from_task(task: JoinHandle<()>) -> Self {
        Subscription { task: Some(task) }
    }

    /// Stops the subscription. When this returns, the listener won't be
    /// called again.
    pub async fn close(mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// A windowed screen's subscription (the activity log, a transcript): a
/// [`Subscription`] whose window can move.
#[derive(Debug)]
pub struct WindowSubscription {
    pub(crate) subscription: Subscription,
    pub(crate) window: watch::Sender<WindowRequest>,
}

impl WindowSubscription {
    pub(crate) fn new(subscription: Subscription, window: watch::Sender<WindowRequest>) -> Self {
        WindowSubscription {
            subscription,
            window,
        }
    }
}

impl WindowSubscription {
    /// Moves the window: follow the end, or show the rows around one entry.
    /// The core answers with patches that turn the current rows into the new
    /// window's rows (or a `Reset` when they don't overlap).
    pub fn set_window(&self, window: WindowRequest) {
        self.window.send_replace(window);
    }

    pub async fn close(self) {
        self.subscription.close().await;
    }
}

const RETRY_FIRST: Duration = Duration::from_millis(50);
const RETRY_MAX: Duration = Duration::from_secs(2);

pub(crate) fn spawn<S: Screen>(
    runtime: &Handle,
    screen: S,
    store: Store,
    request: watch::Receiver<S::Request>,
    frame: Duration,
    metrics: Arc<Metrics>,
) -> Subscription {
    // Subscribed before the first load, so no change between the load and
    // the loop is missed.
    let changes = store.subscribe();
    let task = runtime.spawn(run(screen, store, changes, request, frame, metrics));
    Subscription { task: Some(task) }
}

async fn run<S: Screen>(
    mut screen: S,
    store: Store,
    mut changes: broadcast::Receiver<Change>,
    mut request: watch::Receiver<S::Request>,
    frame: Duration,
    metrics: Arc<Metrics>,
) {
    let mut state: Option<S::State> = None;
    let mut pending: Vec<Change> = Vec::new();
    let mut last_flush: Option<Instant> = None;
    let mut dirty = true; // the first load
    // Screens without a movable request drop their sender at once.
    let mut request_open = true;
    // After a failed update: wait this long before trying again.
    let mut retry: Option<Duration> = None;

    loop {
        if !dirty {
            tokio::select! {
                change = changes.recv() => match change {
                    Ok(change) => if screen.cares(change) {
                        pending.push(change);
                        dirty = true;
                    },
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        pending.extend(Change::ALL);
                        dirty = true;
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                },
                changed = request.changed(), if request_open => match changed {
                    Ok(()) => dirty = true,
                    Err(_) => request_open = false,
                },
            }
            continue;
        }

        if let Some(delay) = retry {
            tokio::time::sleep(delay).await;
        }
        // Coalesce: no more than one batch per frame. The first change after
        // a quiet frame goes out at once.
        if let Some(last) = last_flush {
            let due = last + frame;
            if Instant::now() < due {
                tokio::time::sleep_until(due).await;
            }
        }
        loop {
            match changes.try_recv() {
                Ok(change) => {
                    if screen.cares(change) && !pending.contains(&change) {
                        pending.push(change);
                    }
                }
                Err(broadcast::error::TryRecvError::Lagged(_)) => pending.extend(Change::ALL),
                Err(_) => break,
            }
        }
        let current = request.borrow_and_update().clone();
        let seen = std::mem::take(&mut pending);
        let blocking_store = store.clone();
        let previous = state.take();
        let result = tokio::task::spawn_blocking(move || {
            let outcome = screen.update(&blocking_store, &current, previous.as_ref(), &seen);
            (screen, previous, seen, outcome)
        })
        .await;
        let Ok((returned, previous, seen, outcome)) = result else {
            return; // cancelled while updating
        };
        screen = returned;
        last_flush = Some(Instant::now());
        match outcome {
            Ok((next, patches)) => {
                if !patches.is_empty() {
                    metrics.batch_sent(patches.len());
                    screen.deliver(patches);
                }
                state = Some(next);
                dirty = false;
                retry = None;
            }
            // Keep the old state and the changes it hasn't seen, and try
            // again: soon, then less often while the store keeps failing.
            Err(_) => {
                state = previous;
                pending.splice(0..0, seen);
                retry = Some(retry.map_or(RETRY_FIRST, |d| (d * 2).min(RETRY_MAX)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Mutex;

    use aitvaras_store::StoreConfig;
    use aitvaras_testkit::{ManualClock, SequentialIds};
    use tokio::sync::mpsc;

    use super::*;

    /// Fails every update until one of the failed updates carried a project
    /// change, then succeeds and reports the changes it was given.
    struct Flaky {
        saw_projects_while_failing: bool,
        calls: Arc<Mutex<u32>>,
        delivered: mpsc::UnboundedSender<Vec<Change>>,
    }

    impl Screen for Flaky {
        type Request = ();
        type State = ();
        type Patch = Vec<Change>;

        fn cares(&self, _change: Change) -> bool {
            true
        }

        fn update(
            &mut self,
            _store: &Store,
            _request: &(),
            _previous: Option<&()>,
            changes: &[Change],
        ) -> Result<((), Vec<Vec<Change>>), StoreError> {
            *self.calls.lock().unwrap() += 1;
            if !self.saw_projects_while_failing {
                self.saw_projects_while_failing = changes.contains(&Change::Projects);
                return Err(StoreError::Closed);
            }
            Ok(((), vec![changes.to_vec()]))
        }

        fn deliver(&self, patches: Vec<Vec<Change>>) {
            for patch in patches {
                self.delivered.send(patch).unwrap();
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_update_is_retried_with_the_changes_it_missed() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(StoreConfig {
            path: dir.path().join("core.sqlite"),
            clock: ManualClock::new(),
            ids: SequentialIds::new(),
            readers: 1,
        })
        .unwrap();
        let calls = Arc::new(Mutex::new(0));
        let (sender, mut delivered) = mpsc::unbounded_channel();
        let (_keep, request) = watch::channel(());
        let subscription = spawn(
            &Handle::current(),
            Flaky {
                saw_projects_while_failing: false,
                calls: calls.clone(),
                delivered: sender,
            },
            store.clone(),
            request,
            Duration::from_millis(1),
            Arc::new(Metrics::default()),
        );

        // The first load fails and is retried without any new change.
        let deadline = Instant::now() + Duration::from_secs(10);
        while *calls.lock().unwrap() < 2 {
            assert!(Instant::now() < deadline, "no retry");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        store
            .write(|ctx| ctx.create_project("P").map(drop))
            .await
            .unwrap();

        // The update that finally succeeds still has the project change.
        let changes = tokio::time::timeout(Duration::from_secs(10), delivered.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(changes.contains(&Change::Projects), "{changes:?}");
        subscription.close().await;
    }
}

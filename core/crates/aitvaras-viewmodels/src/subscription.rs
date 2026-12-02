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

/// The activity screen's subscription: a [`Subscription`] whose window can
/// move.
#[derive(Debug)]
pub struct ActivitySubscription {
    pub(crate) subscription: Subscription,
    pub(crate) window: watch::Sender<WindowRequest>,
}

impl ActivitySubscription {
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

    loop {
        if !dirty {
            tokio::select! {
                change = changes.recv() => match change {
                    Ok(change) => if screen.cares(change) {
                        pending.push(change);
                        dirty = true;
                    },
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        pending.extend([Change::Projects, Change::Grants, Change::Approvals, Change::Activity]);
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
                Ok(change) => pending.push(change),
                Err(broadcast::error::TryRecvError::Lagged(_)) => {
                    pending.extend([
                        Change::Projects,
                        Change::Grants,
                        Change::Approvals,
                        Change::Activity,
                    ]);
                }
                Err(_) => break,
            }
        }
        let current = request.borrow_and_update().clone();
        let seen = std::mem::take(&mut pending);
        let blocking_store = store.clone();
        let previous = state.take();
        let result = tokio::task::spawn_blocking(move || {
            let outcome = screen.update(&blocking_store, &current, previous.as_ref(), &seen);
            (screen, previous, outcome)
        })
        .await;
        let Ok((returned, previous, outcome)) = result else {
            return; // cancelled while updating
        };
        screen = returned;
        match outcome {
            Ok((next, patches)) => {
                if !patches.is_empty() {
                    metrics.batch_sent(patches.len());
                    screen.deliver(patches);
                }
                state = Some(next);
            }
            // Keep the old state and try again on the next change.
            Err(_) => state = previous,
        }
        last_flush = Some(Instant::now());
        dirty = false;
    }
}

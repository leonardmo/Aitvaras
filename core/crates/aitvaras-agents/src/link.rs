//! The plumbing both adapters share: a reader task that feeds every CLI line
//! to a protocol state machine, an event queue, and request/response
//! correlation.
//!
//! The protocol state machine is synchronous. It never awaits, so the order
//! of events is exactly the order of CLI lines, and tests are deterministic.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::error::AgentError;
use crate::event::AgentEvent;
use crate::transport::Transport;

/// What handling one frame produced.
#[derive(Debug, Default)]
pub(crate) struct Out {
    pub events: Vec<AgentEvent>,
    /// Frames to write back to the CLI (for example a refusal of a request
    /// the adapter doesn't support).
    pub frames: Vec<Value>,
    /// Responses to requests the adapter sent, keyed by correlation ID.
    pub responses: Vec<(String, Result<Value, Value>)>,
    /// Stop the CLI after delivering this output.
    pub close: bool,
}

pub(crate) type ReplyFuture = std::pin::Pin<Box<dyn Future<Output = Value> + Send>>;

pub(crate) trait Protocol: Send + 'static {
    // A bounded advisory callback. Never hold the protocol mutex across IO.
    fn advisory(&self, _frame: &Value) -> Option<ReplyFuture> {
        None
    }
    fn on_frame(&mut self, frame: Value, out: &mut Out);
    /// Whether the frame shows that the agent gets on: not an answer to
    /// what Aitvaras asked, nor a retry.
    fn is_sign(&self, frame: &Value) -> bool;
    /// The CLI closed its output.
    fn on_closed(&mut self, out: &mut Out);
}

type Waiters = HashMap<String, oneshot::Sender<Result<Value, Value>>>;

pub(crate) struct Link<P> {
    transport: Arc<dyn Transport>,
    state: Arc<Mutex<P>>,
    waiters: Arc<Mutex<Waiters>>,
    events_tx: mpsc::UnboundedSender<AgentEvent>,
    events_rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<AgentEvent>>,
    reader: JoinHandle<()>,
    last_sign: Arc<Mutex<Option<Instant>>>,
    exited: AtomicBool,
}

impl<P> std::fmt::Debug for Link<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link")
            .field("transport", &self.transport)
            .finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Garbage lines tolerated before the session counts as broken.
const MAX_GARBAGE_LINES: usize = 32;

impl<P: Protocol> Link<P> {
    pub fn new(transport: Arc<dyn Transport>, protocol: P) -> Self {
        let state = Arc::new(Mutex::new(protocol));
        let waiters: Arc<Mutex<Waiters>> = Arc::default();
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let last_sign = Arc::default();
        let reader = tokio::spawn(read_loop(
            Arc::clone(&transport),
            Arc::clone(&state),
            Arc::clone(&waiters),
            events_tx.clone(),
            Arc::clone(&last_sign),
        ));
        Self {
            transport,
            state,
            waiters,
            events_tx,
            events_rx: tokio::sync::Mutex::new(events_rx),
            reader,
            last_sign,
            exited: AtomicBool::new(false),
        }
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut P) -> R) -> R {
        f(&mut lock(&self.state))
    }

    pub fn emit(&self, events: impl IntoIterator<Item = AgentEvent>) {
        for event in events {
            let _ = self.events_tx.send(event);
        }
    }

    pub async fn send(&self, frame: &Value) -> Result<(), AgentError> {
        self.transport.send_line(&frame.to_string()).await?;
        Ok(())
    }

    /// Send a request and wait for the response with the same key. `Err`
    /// from the CLI becomes [`AgentError::Protocol`].
    pub async fn request(
        &self,
        key: String,
        frame: &Value,
        timeout: Duration,
    ) -> Result<Result<Value, Value>, AgentError> {
        let (tx, rx) = oneshot::channel();
        lock(&self.waiters).insert(key.clone(), tx);
        if let Err(error) = self.send(frame).await {
            lock(&self.waiters).remove(&key);
            return Err(error);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(_)) => Err(AgentError::InvalidState("the CLI exited")),
            Err(_) => {
                lock(&self.waiters).remove(&key);
                Err(AgentError::Protocol("no response in time"))
            }
        }
    }

    /// `None` once the [`AgentEvent::Exited`] event was delivered.
    pub async fn next_event(&self) -> Option<AgentEvent> {
        if self.exited.load(Ordering::Acquire) {
            return None;
        }
        let event = self.events_rx.lock().await.recv().await?;
        if matches!(event, AgentEvent::Exited { .. }) {
            self.exited.store(true, Ordering::Release);
        }
        Some(event)
    }

    pub fn last_sign(&self) -> Option<Instant> {
        *lock(&self.last_sign)
    }

    pub async fn close(&self) {
        self.transport.close().await;
    }
}

impl<P> Drop for Link<P> {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

async fn read_loop<P: Protocol>(
    transport: Arc<dyn Transport>,
    state: Arc<Mutex<P>>,
    waiters: Arc<Mutex<Waiters>>,
    events: mpsc::UnboundedSender<AgentEvent>,
    last_sign: Arc<Mutex<Option<Instant>>>,
) {
    let mut garbage = 0;
    loop {
        let line = match transport.recv_line().await {
            Ok(Some(line)) => line,
            Ok(None) | Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(frame) = serde_json::from_str::<Value>(&line) else {
            garbage += 1;
            if garbage > MAX_GARBAGE_LINES {
                break;
            }
            continue;
        };
        if lock(&state).is_sign(&frame) {
            *lock(&last_sign) = Some(Instant::now());
        }
        let mut out = Out::default();
        let advisory = lock(&state).advisory(&frame);
        if let Some(reply) = advisory {
            out.frames.push(reply.await);
        } else {
            lock(&state).on_frame(frame, &mut out);
        }
        let close = out.close;
        deliver(&transport, &waiters, &events, out).await;
        if close {
            lock(&waiters).clear();
            transport.close().await;
            return;
        }
    }
    let mut out = Out::default();
    lock(&state).on_closed(&mut out);
    lock(&waiters).clear();
    deliver(&transport, &waiters, &events, out).await;
    transport.close().await;
}

async fn deliver(
    transport: &Arc<dyn Transport>,
    waiters: &Mutex<Waiters>,
    events: &mpsc::UnboundedSender<AgentEvent>,
    out: Out,
) {
    for (key, response) in out.responses {
        if let Some(waiter) = lock(waiters).remove(&key) {
            let _ = waiter.send(response);
        }
    }
    for frame in out.frames {
        let _ = transport.send_line(&frame.to_string()).await;
    }
    for event in out.events {
        let _ = events.send(event);
    }
}

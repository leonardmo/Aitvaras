//! A transport that records what the adapter sends and answers through a
//! script, for tests of exact outgoing frames.

use std::collections::VecDeque;
use std::sync::Mutex;

use aitvaras_agents::{Transport, TransportError};
use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Notify;

type Responder = Box<dyn Fn(&Value) -> Vec<Value> + Send + Sync>;

pub struct Sink {
    sent: Mutex<Vec<Value>>,
    queue: Mutex<VecDeque<Value>>,
    closed: Mutex<bool>,
    respond: Responder,
    notify: Notify,
}

impl std::fmt::Debug for Sink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sink").finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Sink {
    /// `respond` gets every frame the adapter writes and returns the frames
    /// the CLI answers with.
    pub fn new(respond: impl Fn(&Value) -> Vec<Value> + Send + Sync + 'static) -> Self {
        Self {
            sent: Mutex::new(Vec::new()),
            queue: Mutex::new(VecDeque::new()),
            closed: Mutex::new(false),
            respond: Box::new(respond),
            notify: Notify::new(),
        }
    }

    /// What it answers to a frame, for a sink around this one.
    pub fn reply(&self, frame: &Value) -> Vec<Value> {
        (self.respond)(frame)
    }

    /// A frame the CLI sends by itself, later.
    pub fn push(&self, frame: Value) {
        lock(&self.queue).push_back(frame);
        self.notify.notify_waiters();
    }

    pub fn sent(&self) -> Vec<Value> {
        lock(&self.sent).clone()
    }
}

#[async_trait]
impl Transport for Sink {
    async fn send_line(&self, line: &str) -> Result<(), TransportError> {
        let frame: Value =
            serde_json::from_str(line).map_err(|_| TransportError::Unexpected(line.to_owned()))?;
        let answers = (self.respond)(&frame);
        lock(&self.sent).push(frame);
        lock(&self.queue).extend(answers);
        self.notify.notify_waiters();
        Ok(())
    }

    async fn recv_line(&self) -> Result<Option<String>, TransportError> {
        loop {
            let notified = self.notify.notified();
            if let Some(frame) = lock(&self.queue).pop_front() {
                return Ok(Some(frame.to_string()));
            }
            if *lock(&self.closed) {
                return Ok(None);
            }
            notified.await;
        }
    }

    async fn close(&self) {
        *lock(&self.closed) = true;
        self.notify.notify_waiters();
    }

    async fn exit_code(&self) -> Option<i32> {
        None
    }
}

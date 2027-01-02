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
    /// Whether the frame shows that the provider answers. What the CLI says
    /// by itself (a tool that ended, "requesting") doesn't.
    fn is_answer(&self, frame: &Value) -> bool;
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
    last_answer: Arc<Mutex<Option<Instant>>>,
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
        let last_answer = Arc::default();
        let reader = tokio::spawn(read_loop(
            Arc::clone(&transport),
            Arc::clone(&state),
            Arc::clone(&waiters),
            events_tx.clone(),
            Arc::clone(&last_sign),
            Arc::clone(&last_answer),
        ));
        Self {
            transport,
            state,
            waiters,
            events_tx,
            events_rx: tokio::sync::Mutex::new(events_rx),
            reader,
            last_sign,
            last_answer,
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
        // The send too: it waits for a CLI that no longer reads its input.
        let asked = async {
            self.send(frame).await?;
            rx.await
                .map_err(|_| AgentError::InvalidState("the CLI exited"))
        };
        let answer = tokio::time::timeout(timeout, asked)
            .await
            .unwrap_or(Err(AgentError::Protocol("no response in time")));
        if answer.is_err() {
            lock(&self.waiters).remove(&key);
        }
        answer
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
        (*lock(&self.last_sign)).max(self.transport.last_sign())
    }

    pub fn last_answer(&self) -> Option<Instant> {
        *lock(&self.last_answer)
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

/// One line as JSON. A model can write half of a UTF-16 pair into a tool
/// call, and a JavaScript CLI passes it on as an escape (`\ud800`) that
/// isn't text in Rust. It becomes U+FFFD, so that the frame isn't lost: a
/// lost question would leave the CLI waiting forever.
pub(crate) fn parse_line(line: &str) -> Option<Value> {
    serde_json::from_str(line)
        .or_else(|error| {
            if line.contains("\\u") {
                serde_json::from_str(&without_lone_surrogates(line))
            } else {
                Err(error)
            }
        })
        .ok()
}

fn without_lone_surrogates(line: &str) -> String {
    // The code unit of a `\uXXXX` escape at the start of `text`.
    let unit = |text: &str| {
        let hex = text.strip_prefix("\\u")?.get(..4)?;
        u16::from_str_radix(hex, 16).ok()
    };
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let used = match unit(rest) {
            Some(0xD800..=0xDBFF)
                if unit(&rest[6..]).is_some_and(|low| (0xDC00..=0xDFFF).contains(&low)) =>
            {
                12
            }
            Some(0xD800..=0xDFFF) => {
                out.push_str("\\ufffd");
                rest = &rest[6..];
                continue;
            }
            Some(_) => 6,
            // Any other escape, `\\` above all: the character after it
            // starts nothing.
            None => 1 + rest[1..].chars().next().map_or(0, char::len_utf8),
        };
        out.push_str(&rest[..used]);
        rest = &rest[used..];
    }
    out.push_str(rest);
    out
}

async fn read_loop<P: Protocol>(
    transport: Arc<dyn Transport>,
    state: Arc<Mutex<P>>,
    waiters: Arc<Mutex<Waiters>>,
    events: mpsc::UnboundedSender<AgentEvent>,
    last_sign: Arc<Mutex<Option<Instant>>>,
    last_answer: Arc<Mutex<Option<Instant>>>,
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
        let Some(frame) = parse_line(&line) else {
            garbage += 1;
            if garbage > MAX_GARBAGE_LINES {
                break;
            }
            continue;
        };
        if lock(&state).is_sign(&frame) {
            *lock(&last_sign) = Some(Instant::now());
        }
        if lock(&state).is_answer(&frame) {
            *lock(&last_answer) = Some(Instant::now());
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::transport::{ProcessSpec, ProcessTransport, TransportError};

    #[derive(Debug)]
    struct Deaf;

    impl Protocol for Deaf {
        fn on_frame(&mut self, _frame: Value, _out: &mut Out) {}
        fn is_sign(&self, _frame: &Value) -> bool {
            false
        }
        fn is_answer(&self, _frame: &Value) -> bool {
            false
        }
        fn on_closed(&mut self, _out: &mut Out) {}
    }

    /// A CLI waits for its model, whose server answers.
    #[derive(Debug)]
    struct Works(Option<Instant>);

    #[async_trait::async_trait]
    impl Transport for Works {
        async fn send_line(&self, _line: &str) -> Result<(), TransportError> {
            Ok(())
        }
        async fn recv_line(&self) -> Result<Option<String>, TransportError> {
            std::future::pending().await
        }
        async fn close(&self) {}
        async fn exit_code(&self) -> Option<i32> {
            None
        }
        fn last_sign(&self) -> Option<Instant> {
            self.0
        }
    }

    #[tokio::test]
    async fn the_newer_sign_counts_the_clis_or_its_models() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        let signs = [
            (None, None, None),
            (None, Some(now), Some(now)),
            (Some(now), None, Some(now)),
            (Some(now), Some(later), Some(later)),
            (Some(later), Some(now), Some(later)),
        ];
        for (cli, model, newest) in signs {
            let link = Link::new(Arc::new(Works(model)), Deaf);
            *lock(&link.last_sign) = cli;
            assert_eq!(link.last_sign(), newest);
        }
    }

    /// A hung CLI whose input pipe is full: the send counts toward the time
    /// limit (#528), and nothing follows the half line it may have got.
    #[tokio::test]
    async fn a_request_to_a_cli_that_reads_nothing_ends_in_time() {
        let process = ProcessTransport::spawn(&ProcessSpec {
            program: "/bin/sleep".into(),
            args: vec!["30".into()],
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            sandbox: None,
            pi: None,
            model: None,
        })
        .unwrap();
        let link = Link::new(Arc::new(process), Deaf);
        let large = Value::from("x".repeat(4 << 20));
        let asked = link.request("1".into(), &large, Duration::from_millis(200));
        assert!(matches!(
            asked.await.unwrap_err(),
            AgentError::Protocol("no response in time")
        ));
        assert!(lock(&link.waiters).is_empty());
        let next = link.send(&Value::Null).await.unwrap_err();
        assert!(
            matches!(next, AgentError::Transport(TransportError::Closed)),
            "{next:?}"
        );
        link.close().await;
    }
}

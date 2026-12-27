//! An in-process [`Transport`] that plays the CLI's side of a fixture.

use std::sync::Mutex;

use aitvaras_agents::{Transport, TransportError};
use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Notify;

use crate::fixture::{Entry, Fixture, matches};

/// What happens after the last recorded line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The CLI stays alive and silent, like a real one between turns.
    Hang,
    /// The CLI closes its output (exits).
    Exit,
}

#[derive(Debug)]
struct State {
    /// Index of the next entry to deliver or match.
    recv_cursor: usize,
    /// Index of the next `send` entry the client must write.
    next_send: usize,
    /// Indices of matched sends.
    matched: Vec<bool>,
    errors: Vec<String>,
    closed: bool,
}

#[derive(Debug)]
pub struct Replay {
    entries: Vec<Entry>,
    end: End,
    state: Mutex<State>,
    notify: Notify,
}

impl Replay {
    pub fn new(fixture: &Fixture, end: End) -> Self {
        let entries = fixture.entries.clone();
        let state = State {
            recv_cursor: 0,
            next_send: first_send(&entries, 0),
            matched: vec![false; entries.len()],
            errors: Vec::new(),
            closed: false,
        };
        Self {
            entries,
            end,
            state: Mutex::new(state),
            notify: Notify::new(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Mismatches and leftovers, as readable lines. Empty when the client
    /// wrote exactly the recorded frames and read every recorded answer.
    pub fn problems(&self) -> Vec<String> {
        let state = self.state();
        let mut problems = state.errors.clone();
        for (index, entry) in self.entries.iter().enumerate() {
            if let Entry::Send(frame) = entry
                && !state.matched[index]
            {
                problems.push(format!("frame never sent: {frame}"));
            }
        }
        if state.recv_cursor < self.entries.len() {
            problems.push(format!(
                "{} recorded lines never delivered",
                self.entries.len() - state.recv_cursor
            ));
        }
        problems
    }
}

fn first_send(entries: &[Entry], from: usize) -> usize {
    entries
        .iter()
        .skip(from)
        .position(|entry| matches!(entry, Entry::Send(_)))
        .map_or(entries.len(), |i| i + from)
}

#[async_trait]
impl Transport for Replay {
    async fn send_line(&self, line: &str) -> Result<(), TransportError> {
        let mut state = self.state();
        if state.closed {
            return Err(TransportError::Closed);
        }
        let actual: Value = serde_json::from_str(line)
            .map_err(|_| TransportError::Unexpected(format!("not JSON: {line}")))?;
        let index = state.next_send;
        // Asked on the side, at any time, and never needed: a recording
        // without it leaves the question open.
        let asks_usage = |frame: &Value| frame["request"]["subtype"] == "get_usage";
        if asks_usage(&actual)
            && !matches!(self.entries.get(index), Some(Entry::Send(expected)) if asks_usage(expected))
        {
            return Ok(());
        }
        let result = match self.entries.get(index) {
            Some(Entry::Send(expected)) => matches(expected, &actual)
                .map_err(|diff| format!("{diff}\n  expected {expected}\n  sent     {actual}")),
            _ => Err(format!("unexpected extra frame: {actual}")),
        };
        match result {
            Ok(()) => {
                state.matched[index] = true;
                state.next_send = first_send(&self.entries, index + 1);
                drop(state);
                self.notify.notify_waiters();
                Ok(())
            }
            Err(error) => {
                state.errors.push(error.clone());
                drop(state);
                self.notify.notify_waiters();
                Err(TransportError::Unexpected(error))
            }
        }
    }

    async fn recv_line(&self) -> Result<Option<String>, TransportError> {
        loop {
            let notified = self.notify.notified();
            {
                let mut state = self.state();
                if let Some(error) = state.errors.first() {
                    return Err(TransportError::Unexpected(error.clone()));
                }
                // Skip matched sends.
                while let Some(Entry::Send(_)) = self.entries.get(state.recv_cursor) {
                    if !state.matched[state.recv_cursor] {
                        break;
                    }
                    state.recv_cursor += 1;
                }
                match self.entries.get(state.recv_cursor) {
                    Some(Entry::Recv(frame)) if state.next_send > state.recv_cursor => {
                        state.recv_cursor += 1;
                        return Ok(Some(frame.to_string()));
                    }
                    None if state.closed || self.end == End::Exit => return Ok(None),
                    _ if state.closed => return Ok(None),
                    _ => {}
                }
            }
            notified.await;
        }
    }

    async fn close(&self) {
        self.state().closed = true;
        self.notify.notify_waiters();
    }

    async fn exit_code(&self) -> Option<i32> {
        self.state().closed.then_some(0)
    }
}

/// One process's view of a [`Replay`] that spans several processes (resume
/// and fork restart the CLI). Closing it ends only this process; the
/// recording goes on for the next one.
#[derive(Debug)]
pub struct Process(pub std::sync::Arc<Replay>);

#[async_trait]
impl Transport for Process {
    async fn send_line(&self, line: &str) -> Result<(), TransportError> {
        self.0.send_line(line).await
    }

    async fn recv_line(&self) -> Result<Option<String>, TransportError> {
        self.0.recv_line().await
    }

    async fn close(&self) {}

    async fn exit_code(&self) -> Option<i32> {
        None
    }
}

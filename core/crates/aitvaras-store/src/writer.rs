//! The writer thread: one connection, group commit.
//!
//! Jobs queued while a transaction runs are committed together in the next
//! one, which keeps bursts (a fast agent, a seeded log) to a few fsyncs.
//! Each job runs in its own savepoint: a failing or panicking job is rolled
//! back alone and reports its error; the others still commit.

use std::any::Any;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use aitvaras_model::IdSource;
use aitvaras_sync::{HybridClock, PhysicalClock};
use rusqlite::Connection;
use tokio::sync::{broadcast, oneshot};

use crate::error::StoreError;
use crate::history;
use crate::replication::sync_wall_limit;
use crate::store::{Change, ClockHandle, WriteCtx, encode_timestamp};

/// Most jobs committed in one transaction.
const MAX_BATCH: usize = 256;
/// Recheck wall time at least this often while ops are quarantined. The
/// system clock can jump while the writer is waiting on a monotonic timer.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(30);
/// The pause before each step of the history index's backlog, for writes
/// that come one after the other.
const INDEX_PAUSE: Duration = Duration::from_millis(10);

type JobFn = Box<dyn FnOnce(&mut WriteCtx<'_>) -> Result<Box<dyn Any + Send>, StoreError> + Send>;
type Reply = oneshot::Sender<Result<Box<dyn Any + Send>, StoreError>>;

pub(crate) struct Job {
    pub(crate) run: JobFn,
    pub(crate) reply: Reply,
}

pub(crate) struct WriterState {
    pub(crate) conn: Connection,
    pub(crate) clock: HybridClock<ClockHandle>,
    pub(crate) physical: ClockHandle,
    pub(crate) ids: Arc<dyn IdSource>,
    pub(crate) changes: broadcast::Sender<Change>,
}

pub(crate) struct Writer {
    state: WriterState,
    jobs: mpsc::Receiver<Job>,
}

impl Writer {
    pub(crate) fn new(state: WriterState, jobs: mpsc::Receiver<Job>) -> Self {
        Self { state, jobs }
    }

    pub(crate) fn run(mut self) {
        let mut retry_at = self.retry_at();
        let mut behind = history::behind(&self.state.conn).unwrap_or(false);
        loop {
            let retries = retry_at.is_some_and(|at| at <= Instant::now());
            if behind && !retries {
                match self.jobs.recv_timeout(INDEX_PAUSE) {
                    Ok(job) => retry_at = self.commit_with(job, retry_at),
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    // After a failure the rest waits for the next start.
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        behind = history::catch_up(&mut self.state.conn)
                            .and_then(|()| history::behind(&self.state.conn))
                            .unwrap_or(false);
                    }
                }
                continue;
            }
            let first = match retry_at {
                Some(at) if at <= Instant::now() => Err(mpsc::RecvTimeoutError::Timeout),
                Some(at) => self
                    .jobs
                    .recv_timeout(at.saturating_duration_since(Instant::now())),
                None => self
                    .jobs
                    .recv()
                    .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            };
            let first = match first {
                Ok(job) => job,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let (reply, result) = oneshot::channel();
                    self.commit(vec![Job {
                        run: Box::new(|ctx| {
                            ctx.retry_quarantined()?;
                            Ok(Box::new(()))
                        }),
                        reply,
                    }]);
                    retry_at = match result.blocking_recv() {
                        Ok(Ok(_)) => self.retry_at(),
                        _ => Some(Instant::now() + MAX_RETRY_WAIT),
                    };
                    continue;
                }
            };
            retry_at = self.commit_with(first, retry_at);
        }
    }

    /// Commits `first` and the jobs that wait behind it. Returns when to
    /// look at the quarantine again.
    fn commit_with(&mut self, first: Job, retry_at: Option<Instant>) -> Option<Instant> {
        let mut batch = vec![first];
        while batch.len() < MAX_BATCH {
            match self.jobs.try_recv() {
                Ok(job) => batch.push(job),
                Err(_) => break,
            }
        }
        if self.commit(batch) {
            self.retry_at()
        } else {
            retry_at
        }
    }

    fn retry_at(&self) -> Option<Instant> {
        let wall = self
            .state
            .conn
            .query_row("SELECT MIN(wall) FROM quarantined_ops", [], |row| {
                row.get::<_, Option<i64>>(0)
            });
        let wait = match wall {
            Ok(None) => return None,
            Ok(Some(wall)) => {
                let allowed = sync_wall_limit(self.state.physical.now_ms());
                let remaining_ms = u64::try_from(wall.saturating_sub(allowed)).unwrap_or_default();
                Duration::from_millis(remaining_ms).min(MAX_RETRY_WAIT)
            }
            Err(_) => MAX_RETRY_WAIT,
        };
        Some(Instant::now() + wait)
    }

    /// Returns whether the quarantine changed in this commit.
    fn commit(&mut self, batch: Vec<Job>) -> bool {
        if let Err(error) = self.state.conn.execute_batch("BEGIN IMMEDIATE") {
            let message = error.to_string();
            for job in batch {
                let _ = job.reply.send(Err(StoreError::Corrupt(message.clone())));
            }
            return false;
        }

        let mut results = Vec::with_capacity(batch.len());
        let mut changes: Vec<Change> = Vec::new();
        let mut clock_used = false;
        for job in batch {
            let outcome = self.run_job(job.run, &mut clock_used);
            match outcome {
                Ok((value, job_changes)) => {
                    for change in job_changes {
                        if !changes.contains(&change) {
                            changes.push(change);
                        }
                    }
                    results.push((job.reply, Ok(value)));
                }
                Err(error) => results.push((job.reply, Err(error))),
            }
        }

        let committed = self
            .persist_clock(clock_used)
            .and_then(|()| history::refresh(&self.state.conn))
            .and_then(|()| {
                self.state
                    .conn
                    .execute_batch("COMMIT")
                    .map_err(StoreError::from)
            });
        match committed {
            Ok(()) => {
                let quarantine_changed = changes.contains(&Change::SyncClock);
                if changes.contains(&Change::Memories) {
                    crate::memory::finish_erasing(&self.state.conn);
                }
                for change in changes {
                    // No receivers is fine: nobody is watching yet.
                    let _ = self.state.changes.send(change);
                }
                for (reply, result) in results {
                    let _ = reply.send(result);
                }
                quarantine_changed
            }
            Err(error) => {
                let _ = self.state.conn.execute_batch("ROLLBACK");
                let message = error.to_string();
                for (reply, result) in results {
                    let failed = match result {
                        Ok(_) => Err(StoreError::Corrupt(format!("commit failed: {message}"))),
                        Err(error) => Err(error),
                    };
                    let _ = reply.send(failed);
                }
                false
            }
        }
    }

    fn run_job(
        &mut self,
        run: JobFn,
        clock_used: &mut bool,
    ) -> Result<(Box<dyn Any + Send>, Vec<Change>), StoreError> {
        self.state.conn.execute_batch("SAVEPOINT job")?;
        let state = &mut self.state;
        let mut ctx = WriteCtx {
            conn: &state.conn,
            clock: &mut state.clock,
            clock_used,
            ids: state.ids.as_ref(),
            physical: &state.physical,
            changes: Vec::new(),
        };
        let result = aitvaras_contain::caught_now(|| run(&mut ctx));
        let changes = std::mem::take(&mut ctx.changes);
        let result = match result {
            Ok(result) => result,
            Err(caught) => Err(StoreError::WritePanicked(caught)),
        };
        match result {
            Ok(value) => {
                self.state.conn.execute_batch("RELEASE job")?;
                Ok((value, changes))
            }
            Err(error) => {
                self.state
                    .conn
                    .execute_batch("ROLLBACK TO job; RELEASE job")?;
                Err(error)
            }
        }
    }

    fn persist_clock(&self, clock_used: bool) -> Result<(), StoreError> {
        let Some(last) = clock_used.then(|| self.state.clock.last()).flatten() else {
            return Ok(());
        };
        self.state.conn.execute(
            "INSERT INTO meta (key, value) VALUES ('hlc', ?1)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [encode_timestamp(last)],
        )?;
        Ok(())
    }
}

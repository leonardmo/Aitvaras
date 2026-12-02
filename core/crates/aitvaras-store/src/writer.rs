//! The writer thread: one connection, group commit.
//!
//! Jobs queued while a transaction runs are committed together in the next
//! one, which keeps bursts (a fast agent, a seeded log) to a few fsyncs.
//! Each job runs in its own savepoint: a failing or panicking job is rolled
//! back alone and reports its error; the others still commit.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::mpsc;

use aitvaras_model::IdSource;
use aitvaras_sync::HybridClock;
use rusqlite::Connection;
use tokio::sync::{broadcast, oneshot};

use crate::error::StoreError;
use crate::store::{Change, ClockHandle, WriteCtx, encode_timestamp};

/// Most jobs committed in one transaction.
const MAX_BATCH: usize = 256;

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
        while let Ok(first) = self.jobs.recv() {
            let mut batch = vec![first];
            while batch.len() < MAX_BATCH {
                match self.jobs.try_recv() {
                    Ok(job) => batch.push(job),
                    Err(_) => break,
                }
            }
            self.commit(batch);
        }
    }

    fn commit(&mut self, batch: Vec<Job>) {
        if let Err(error) = self.state.conn.execute_batch("BEGIN IMMEDIATE") {
            let message = error.to_string();
            for job in batch {
                let _ = job.reply.send(Err(StoreError::Corrupt(message.clone())));
            }
            return;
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

        let committed = self.persist_clock(clock_used).and_then(|()| {
            self.state
                .conn
                .execute_batch("COMMIT")
                .map_err(StoreError::from)
        });
        match committed {
            Ok(()) => {
                for change in changes {
                    // No receivers is fine: nobody is watching yet.
                    let _ = self.state.changes.send(change);
                }
                for (reply, result) in results {
                    let _ = reply.send(result);
                }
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
        let result = catch_unwind(AssertUnwindSafe(|| run(&mut ctx)));
        let changes = std::mem::take(&mut ctx.changes);
        let result = match result {
            Ok(result) => result,
            Err(panic) => Err(StoreError::WritePanicked(panic_message(&panic))),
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

fn panic_message(panic: &Box<dyn Any + Send>) -> String {
    if let Some(text) = panic.downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = panic.downcast_ref::<String>() {
        text.clone()
    } else {
        "unknown panic".to_owned()
    }
}

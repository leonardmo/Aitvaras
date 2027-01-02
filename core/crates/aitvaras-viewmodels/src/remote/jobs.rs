//! What a device does for another one and can't answer within one message:
//! it waits for the user's answer on a card (D14), or for a commit's hooks.
//!
//! So it is started once under an ID, and the app asks for its result until
//! there is one. A connection that breaks meanwhile neither ends nor repeats
//! it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_contain::lock;
use aitvaras_mesh::DeviceId;
use tokio::sync::watch;
use tokio::time::Instant;
use uuid::Uuid;

use super::devices::DeviceLink;
use super::wire::{Action, Reply};
use crate::core::RemoteDevice;
use crate::error::CoreError;

/// How long the device waits with "not yet"; less than the app's deadline.
const ANSWER_WITHIN: Duration = Duration::from_secs(5);
/// How long the app goes on asking a device that doesn't answer.
const AWAY_WITHIN: Duration = Duration::from_secs(60);
const ASK_AGAIN: Duration = Duration::from_secs(1);
/// Jobs of one device and kind that may wait at once.
const MAX_WAITING: usize = 8;
/// How long a result waits to be fetched.
const KEPT: Duration = Duration::from_secs(60 * 60);

/// How far a job is.
#[derive(Clone, Debug)]
pub(super) enum Progress<T> {
    Runs,
    /// It waits for this card.
    Asks {
        card: String,
        summary: String,
    },
    Done(Result<T, CoreError>),
}

impl<T> Progress<T> {
    fn is_done(&self) -> bool {
        matches!(self, Progress::Done(_))
    }
}

/// Where a job says that it waits for a card.
pub(super) struct Card<T>(Arc<watch::Sender<Progress<T>>>);

impl<T> Card<T> {
    pub(super) fn show(self, card: String, summary: String) {
        self.0.send_replace(Progress::Asks { card, summary });
    }
}

struct Job<T> {
    progress: watch::Receiver<Progress<T>>,
    started: Instant,
}

/// The jobs of one kind that other devices started here.
pub(super) struct Jobs<T> {
    all: Mutex<HashMap<(DeviceId, Uuid), Job<T>>>,
    /// What the user does when a job is gone, as a sentence.
    look: &'static str,
}

impl<T: Clone + Send + Sync + 'static> Jobs<T> {
    pub(super) fn new(look: &'static str) -> Self {
        Jobs {
            all: Mutex::default(),
            look,
        }
    }

    /// The same `id` again starts nothing new.
    pub(super) fn start<F>(
        &self,
        from: DeviceId,
        id: Uuid,
        work: impl FnOnce(Card<T>) -> F,
    ) -> Result<(), CoreError>
    where
        F: Future<Output = Result<T, CoreError>> + Send + 'static,
    {
        let mut jobs = lock(&self.all);
        jobs.retain(|_, job| !job.progress.borrow().is_done() || job.started.elapsed() < KEPT);
        if jobs.contains_key(&(from, id)) {
            return Ok(());
        }
        let waiting = jobs
            .iter()
            .filter(|((of, _), job)| *of == from && !job.progress.borrow().is_done())
            .count();
        if waiting >= MAX_WAITING {
            return Err(CoreError::Invalid {
                message: "Answer the cards that wait first.".into(),
            });
        }
        let (sender, progress) = watch::channel(Progress::Runs);
        let sender = Arc::new(sender);
        let work = work(Card(sender.clone()));
        tokio::spawn(async move {
            let result = work.await;
            sender.send_replace(Progress::Done(result));
        });
        let started = Instant::now();
        jobs.insert((from, id), Job { progress, started });
        Ok(())
    }

    /// How far it is, as soon as `enough` or after a moment.
    async fn look_at(
        &self,
        from: DeviceId,
        id: Uuid,
        enough: impl FnMut(&Progress<T>) -> bool,
    ) -> Result<Progress<T>, CoreError> {
        let stopped = || CoreError::Invalid {
            message: format!(
                "Aitvaras restarted there before this was done. {}",
                self.look
            ),
        };
        let mut progress = {
            let jobs = lock(&self.all);
            jobs.get(&(from, id)).ok_or_else(stopped)?.progress.clone()
        };
        let waited = tokio::time::timeout(ANSWER_WITHIN, progress.wait_for(enough))
            .await
            .map(|seen| seen.map(drop));
        if let Ok(Err(_)) = waited {
            return Err(stopped());
        }
        Ok(progress.borrow().clone())
    }

    /// What it came to, once it is done; how far it is after a moment.
    pub(super) async fn result(&self, from: DeviceId, id: Uuid) -> Result<Progress<T>, CoreError> {
        self.look_at(from, id, Progress::is_done).await
    }

    /// Its card, or what it came to without one.
    pub(super) async fn card(&self, from: DeviceId, id: Uuid) -> Result<Progress<T>, CoreError> {
        let enough = |progress: &Progress<T>| !matches!(progress, Progress::Runs);
        self.look_at(from, id, enough).await
    }
}

impl RemoteDevice {
    /// Has `start` done there once and asks with `again` until `done` finds a
    /// result in a reply. `look`: where the user sees whether it was done,
    /// should the device stay away.
    pub(super) async fn job<T>(
        &self,
        start: Action,
        again: Action,
        look: &str,
        mut done: impl FnMut(Reply) -> Result<Option<T>, CoreError>,
    ) -> Result<T, CoreError> {
        let online = || self.client.link(&self.device()) == Some(DeviceLink::Online);
        let was_online = online();
        let mut reply = self.act(start.clone()).await;
        // A device that went away just now may have got it, and only its
        // answer is lost. The same ID again starts nothing a second time.
        let maybe = was_online && !online();
        let mut started = false;
        let mut away: Option<Instant> = None;
        loop {
            match reply {
                Ok(reply) => {
                    if let Some(result) = done(reply)? {
                        return Ok(result);
                    }
                    started = true;
                    away = None;
                }
                // It goes on there, whatever the connection does.
                Err(CoreError::Unreachable { .. })
                    if (started || maybe)
                        && away.get_or_insert_with(Instant::now).elapsed() < AWAY_WITHIN =>
                {
                    tokio::time::sleep(ASK_AGAIN).await;
                }
                Err(CoreError::Unreachable { message }) if started || maybe => {
                    return Err(CoreError::Unreachable {
                        message: format!(
                            "{message} It may still be done there. {look} once it's back."
                        ),
                    });
                }
                Err(error) => return Err(error),
            }
            let next = if started { &again } else { &start };
            reply = self.act(next.clone()).await;
        }
    }
}

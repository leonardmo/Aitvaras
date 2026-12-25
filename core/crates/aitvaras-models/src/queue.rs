//! One line per model: a model server answers one request at a time well,
//! and several at once badly. The user's chats go before background jobs.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::oneshot;

/// Whose request it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    /// A chat the user waits for.
    Chat,
    Background,
}

#[derive(Debug, Default)]
struct Line {
    busy: bool,
    chats: VecDeque<oneshot::Sender<Permit>>,
    background: VecDeque<oneshot::Sender<Permit>>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Queue(Arc<Mutex<Line>>);

/// The model is this request's until it is dropped. A request that is given
/// up while it waits leaves the line by itself.
#[derive(Debug)]
pub(crate) struct Permit(Option<Queue>);

impl Queue {
    fn line(&self) -> MutexGuard<'_, Line> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether anyone else holds it.
    pub(crate) fn in_use(&self) -> bool {
        Arc::strong_count(&self.0) > 1
    }

    pub(crate) async fn turn(&self, priority: Priority) -> Permit {
        loop {
            let waiting = {
                let mut line = self.line();
                if !line.busy {
                    line.busy = true;
                    return Permit(Some(self.clone()));
                }
                let (next, waiting) = oneshot::channel();
                match priority {
                    Priority::Chat => line.chats.push_back(next),
                    Priority::Background => line.background.push_back(next),
                }
                waiting
            };
            if let Ok(permit) = waiting.await {
                return permit;
            }
        }
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let Some(queue) = self.0.take() else { return };
        loop {
            let next = {
                let mut line = queue.line();
                let next = line.chats.pop_front();
                let Some(next) = next.or_else(|| line.background.pop_front()) else {
                    line.busy = false;
                    return;
                };
                next
            };
            match next.send(Permit(Some(queue.clone()))) {
                // Dropped unread, it passes the turn on by itself.
                Ok(()) => return,
                // Given up: the one after it.
                Err(mut unused) => unused.0 = None,
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn chats_go_before_background_jobs() {
        let queue = Queue::default();
        let first = queue.turn(Priority::Background).await;
        let (done, mut order) = mpsc::unbounded_channel();
        let mut waiting = Vec::new();
        for (name, priority) in [
            ("job 1", Priority::Background),
            ("chat 1", Priority::Chat),
            ("job 2", Priority::Background),
            ("chat 2", Priority::Chat),
        ] {
            let (queue, done) = (queue.clone(), done.clone());
            waiting.push(tokio::spawn(async move {
                let _permit = queue.turn(priority).await;
                done.send(name).unwrap();
            }));
            tokio::task::yield_now().await;
        }
        assert!(order.try_recv().is_err());
        drop(first);
        for expected in ["chat 1", "chat 2", "job 1", "job 2"] {
            assert_eq!(order.recv().await, Some(expected));
        }
    }

    #[tokio::test]
    async fn a_request_that_is_given_up_holds_nobody_up() {
        let queue = Queue::default();
        let first = queue.turn(Priority::Chat).await;
        let mut left = Box::pin(queue.turn(Priority::Chat));
        assert!(futures::poll!(&mut left).is_pending());
        drop(left);
        // This one leaves when its turn was already given to it.
        let mut sent = Box::pin(queue.turn(Priority::Chat));
        assert!(futures::poll!(&mut sent).is_pending());
        drop(first);
        drop(sent);
        let next = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            queue.turn(Priority::Background),
        );
        assert!(next.await.is_ok());
    }
}

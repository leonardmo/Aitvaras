//! Keeps an error inside the part it belongs to (#576).
//!
//! A panic is a mistake in Aitvaras. It must not end the app, and Tokio must
//! not swallow it either: a call turns it into an error ([`caught`],
//! [`caught_now`]), a background task starts again ([`supervised`]).
//!
//! **What a panic said is never kept.** Its message can quote whatever the
//! code was working on, such as chat text or a key. Only the place in the
//! code is, which [`install`] records.

use std::any::Any;
use std::cell::RefCell;
use std::fmt;
use std::future::{Future, poll_fn};
use std::panic::{AssertUnwindSafe, Location, catch_unwind};
use std::pin::pin;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::task::Poll;
use std::time::Duration;

use tokio::time::Instant;

/// A panic that was caught: where it happened, if [`install`] ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caught {
    place: Option<String>,
    /// No panic: the task was stopped, as when Aitvaras closes.
    stopped: bool,
}

impl Caught {
    fn take(_message: Box<dyn Any + Send>) -> Self {
        Caught {
            place: PLACE.with(|place| place.borrow_mut().take()),
            stopped: false,
        }
    }

    /// The place in Aitvaras's code, such as `aitvaras-chat/src/service.rs:120`.
    pub fn place(&self) -> Option<&str> {
        self.place.as_deref()
    }
}

impl fmt::Display for Caught {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.stopped {
            return f.write_str("Aitvaras stopped before this was finished.");
        }
        f.write_str("Something went wrong inside Aitvaras, so this wasn't finished.")?;
        match &self.place {
            Some(place) => write!(f, " ({place})"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for Caught {}

/// For the message of a task that ended early. Tokio's own quotes the panic.
impl From<tokio::task::JoinError> for Caught {
    fn from(error: tokio::task::JoinError) -> Self {
        Caught {
            place: None,
            stopped: error.is_cancelled(),
        }
    }
}

thread_local! {
    /// Where this thread last panicked. Whoever catches it runs on the same
    /// thread, right after.
    static PLACE: RefCell<Option<String>> = const { RefCell::new(None) };
}

static LOG: OnceLock<fn(&str)> = OnceLock::new();

/// Records the place of every panic from now on, and tells `log` about it,
/// instead of Rust's own report, which quotes the panic's message. The first
/// call counts; later ones change nothing.
pub fn install(log: fn(&str)) {
    if LOG.set(log).is_err() {
        return;
    }
    std::panic::set_hook(Box::new(|info| {
        let place = info.location().map(place_of);
        let line = format!(
            "error inside Aitvaras at {}",
            place.as_deref().unwrap_or("an unknown place")
        );
        // Not while the thread ends; then nobody catches it either.
        let _ = PLACE.try_with(|kept| {
            if let Ok(mut kept) = kept.try_borrow_mut() {
                *kept = place;
            }
        });
        if let Some(log) = LOG.get() {
            log(&line);
        }
    }));
}

/// From the crate's folder on: what comes before it is a path of the machine
/// that built Aitvaras.
fn place_of(location: &Location<'_>) -> String {
    let file = location.file().replace('\\', "/");
    let mut parts: Vec<&str> = file.rsplit('/').collect();
    let crate_folder = parts
        .iter()
        .position(|part| matches!(*part, "src" | "tests"));
    parts.truncate(crate_folder.map_or(1, |src| src + 2));
    parts.reverse();
    format!("{}:{}", parts.join("/"), location.line())
}

/// Runs `f`; a panic in it comes back as an error.
///
/// What `f` changed before it panicked stays changed: the caller drops it or
/// starts it over.
pub fn caught_now<T>(f: impl FnOnce() -> T) -> Result<T, Caught> {
    catch_unwind(AssertUnwindSafe(f)).map_err(Caught::take)
}

/// Like [`caught_now`], for a future. It is dropped when this returns, and
/// with it whatever it held.
pub async fn caught<F: Future>(future: F) -> Result<F::Output, Caught> {
    let mut future = pin!(future);
    poll_fn(
        |cx| match catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(cx))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(value)) => Poll::Ready(Ok(value)),
            Err(panic) => Poll::Ready(Err(Caught::take(panic))),
        },
    )
    .await
}

const PAUSE_FIRST: Duration = Duration::from_millis(500);
const PAUSE_MAX: Duration = Duration::from_secs(60);

/// A background task that has to go on: when it panics, `make` makes it
/// again, after a pause that doubles up to a minute. A run longer than that
/// minute starts the pauses over. It ends when a run ends by itself.
///
/// `make` subscribes to what the task listens to, so a new run misses only
/// what changed during the pause.
pub async fn supervised<F: Future<Output = ()>>(mut make: impl FnMut() -> F) {
    let mut pause = PAUSE_FIRST;
    loop {
        let began = Instant::now();
        // `make` too may panic.
        if caught(async { make().await }).await.is_ok() {
            return;
        }
        if began.elapsed() > PAUSE_MAX {
            pause = PAUSE_FIRST;
        }
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(PAUSE_MAX);
    }
}

/// Locks `mutex`, also after a panic while it was held. Without this, one
/// panic would end everything else that needs the lock. For data that is
/// whole after every single step, such as one map or one slot.
pub fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn installed() {
        install(|line| lock(&SAID).push(line.to_owned()));
    }

    #[test]
    fn a_panic_becomes_an_error_that_names_only_the_place() {
        installed();
        let secret = "the text of a chat";
        let caught = caught_now(|| -> () { panic!("{secret}") }).unwrap_err();
        let place = caught.place().unwrap();
        assert!(place.starts_with("aitvaras-contain/src/lib.rs:"), "{place}");
        assert!(caught.to_string().contains(place));
        assert!(!format!("{caught} {caught:?}").contains(secret));
        let said = lock(&SAID).join("\n");
        assert!(said.contains(place), "{said}");
        assert!(!said.contains(secret), "{said}");
    }

    #[tokio::test]
    async fn a_future_that_panics_lets_go_of_what_it_held() {
        installed();
        let held = Arc::new(tokio::sync::Mutex::new(()));
        let inside = held.clone();
        let result = caught(async move {
            let _guard = inside.lock().await;
            tokio::task::yield_now().await;
            panic!("later");
        })
        .await;
        let result: Result<(), Caught> = result;
        assert!(result.unwrap_err().place().is_some());
        assert!(held.try_lock().is_ok());
        assert_eq!(caught(async { 7 }).await, Ok(7));
    }

    #[tokio::test]
    async fn the_end_of_a_task_never_quotes_its_panic() {
        let ended = tokio::spawn(async { panic!("quoted") }).await;
        let ended: Result<(), _> = ended;
        let said = Caught::from(ended.unwrap_err()).to_string();
        assert!(said.starts_with("Something went wrong"), "{said}");
        let task = tokio::spawn(std::future::pending::<()>());
        task.abort();
        let said = Caught::from(task.await.unwrap_err()).to_string();
        assert!(said.starts_with("Aitvaras stopped"), "{said}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_background_task_starts_again_with_growing_pauses() {
        let runs = Arc::new(AtomicU32::new(0));
        let counted = runs.clone();
        let began = Instant::now();
        supervised(move || {
            let run = counted.fetch_add(1, Ordering::SeqCst);
            // Before the future exists, too.
            assert!(run != 0, "first");
            async move { assert!(run >= 4, "again") }
        })
        .await;
        assert_eq!(runs.load(Ordering::SeqCst), 5);
        // 0.5 + 1 + 2 + 4 seconds.
        assert_eq!(began.elapsed().as_millis() / 100, 75);
    }

    #[tokio::test(start_paused = true)]
    async fn a_task_that_keeps_failing_waits_at_most_a_minute() {
        let runs = Arc::new(AtomicU32::new(0));
        let counted = runs.clone();
        let task = tokio::spawn(supervised(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            async { panic!("always") }
        }));
        tokio::time::sleep(Duration::from_secs(3600)).await;
        let runs = runs.load(Ordering::SeqCst);
        assert!((60..=70).contains(&runs), "{runs}");
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }

    #[test]
    fn a_lock_works_after_a_panic_that_held_it() {
        let map = Mutex::new(vec![1]);
        let _ = caught_now(|| {
            let _guard = map.lock().unwrap();
            panic!("held");
        });
        assert!(map.is_poisoned());
        lock(&map).push(2);
        assert_eq!(*lock(&map), [1, 2]);
    }
}

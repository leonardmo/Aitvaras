//! Context sizes that a server's list leaves out, asked for one model at a
//! time.
//!
//! Ollama's list has no size for some models (its MLX format), but
//! `/api/show` does. The answers are kept: the list is read every few seconds
//! while somebody looks.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

/// How long the list waits for all of them. What comes later is asked again.
pub(crate) const TOGETHER: Duration = Duration::from_secs(2);
/// How many are asked at once.
pub(crate) const AT_ONCE: usize = 8;
/// When a model that didn't say is asked again.
const AGAIN: Duration = Duration::from_secs(60);

/// How long a model whose size loading didn't tell either isn't loaded for it
/// again.
const SILENT: Duration = Duration::from_secs(60 * 60);

/// Which models are asked for a missing size.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Ask<'a> {
    Every(&'a Sizes),
    /// Only this one: a chat waits.
    One(&'a Sizes, &'a str),
    Nobody,
}

impl<'a> Ask<'a> {
    /// Where to look and keep the size of `model`, if it is asked at all.
    pub(crate) fn sizes(self, model: &str) -> Option<&'a Sizes> {
        match self {
            Ask::Every(sizes) => Some(sizes),
            Ask::One(sizes, one) => (one == model).then_some(sizes),
            Ask::Nobody => None,
        }
    }
}

/// A model as its server has it now: the digest changes with its content.
pub(crate) type Which = (SocketAddr, String, Option<String>);

#[derive(Clone, Copy, Debug)]
struct Kept {
    tokens: Option<u64>,
    /// `None` keeps it as long as the model is listed.
    until: Option<Instant>,
}

#[derive(Debug, Default)]
pub(crate) struct Sizes {
    kept: Mutex<HashMap<Which, Kept>>,
    /// Models that were loaded and still didn't say, until then.
    silent: Mutex<HashMap<(SocketAddr, String), Instant>>,
}

impl Sizes {
    fn lock(&self) -> MutexGuard<'_, HashMap<Which, Kept>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_silent(&self) -> MutexGuard<'_, HashMap<(SocketAddr, String), Instant>> {
        self.silent.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Loading `model` didn't tell its size.
    pub(crate) fn told_nothing(&self, at: SocketAddr, model: &str) {
        let mut silent = self.lock_silent();
        silent.retain(|_, until| Instant::now() < *until);
        silent.insert((at, model.to_owned()), Instant::now() + SILENT);
    }

    pub(crate) fn is_silent(&self, at: SocketAddr, model: &str) -> bool {
        self.lock_silent()
            .get(&(at, model.to_owned()))
            .is_some_and(|until| Instant::now() < *until)
    }

    /// `None` when it has to be asked; `Some(None)` when it was, not long
    /// ago, and didn't say.
    pub(crate) fn known(&self, which: &Which) -> Option<Option<u64>> {
        let kept = self.lock().get(which).copied()?;
        kept.until
            .is_none_or(|until| Instant::now() < until)
            .then_some(kept.tokens)
    }

    /// Before asking, with `None`: a model whose answer never comes isn't
    /// asked every time.
    pub(crate) fn keep(&self, which: Which, tokens: Option<u64>) {
        // Without a digest nothing says that it is still the same model.
        let lasts = tokens.is_some() && which.2.is_some();
        let until = (!lasts).then(|| Instant::now() + AGAIN);
        self.lock().insert(which, Kept { tokens, until });
    }

    /// Forgets what the server at `at` doesn't list any more.
    pub(crate) fn only(&self, at: SocketAddr, listed: impl Fn(&Which) -> bool) {
        self.lock()
            .retain(|which, _| which.0 != at || listed(which));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_silent_model_is_asked_again_after_an_hour() {
        let sizes = Sizes::default();
        let at: SocketAddr = "127.0.0.1:1".parse().unwrap();
        sizes.told_nothing(at, "a");
        assert!(sizes.is_silent(at, "a") && !sizes.is_silent(at, "b"));
        tokio::time::advance(SILENT).await;
        assert!(!sizes.is_silent(at, "a"));
    }
}

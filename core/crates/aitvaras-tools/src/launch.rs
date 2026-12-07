//! Per-launch tokens. Each CLI launch gets a fresh random token in its
//! environment; the helper presents it, and the gateway serves that launch
//! only while its [`LaunchRegistration`] lives.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};

use aitvaras_model::{ChatId, Mode, ProjectId};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

/// What changes during a launch and matters to each call: the chat's mode
/// and the turn that's running (for the read roll-ups).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallState {
    pub mode: Mode,
    pub turn: Option<String>,
}

/// What a token binds a launch to.
#[derive(Clone, Debug)]
pub struct LaunchContext {
    pub chat: Option<ChatId>,
    /// Servers are on or off per project; a launch without a project sees
    /// none of the user's servers.
    pub project: Option<ProjectId>,
    /// The project's folder: stdio servers start here.
    pub cwd: PathBuf,
    /// The agent, such as `claude` or `codex`, for provenance.
    pub agent: String,
    /// The account profile it runs on.
    pub profile: String,
    pub state: watch::Receiver<CallState>,
    /// The launch may ask to run one command outside Aitvaras's sandbox
    /// (`run_outside_sandbox`, D31). Never for background jobs or the
    /// Aitvaras chat.
    pub may_leave_sandbox: bool,
}

/// A launch's token, for the CLI's environment only. Never in `Debug`
/// output, logs or a command line.
#[derive(Clone, PartialEq, Eq)]
pub struct GatewayToken(Zeroizing<String>);

impl GatewayToken {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for GatewayToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GatewayToken(…)")
    }
}

/// The longest token the handshake accepts. Real ones are 43 characters.
pub(crate) const MAX_TOKEN_LEN: usize = 128;

type Key = [u8; 32];

pub(crate) struct Launch {
    pub(crate) context: LaunchContext,
    /// Cancelled when the registration drops: every session of the launch
    /// ends.
    pub(crate) ended: CancellationToken,
}

#[derive(Default)]
pub(crate) struct Launches {
    // Keyed by the token's SHA-256, so a lookup never compares token text.
    map: Mutex<HashMap<Key, Arc<Launch>>>,
}

impl Launches {
    pub(crate) fn register(
        self: &Arc<Self>,
        context: LaunchContext,
    ) -> Result<LaunchRegistration, getrandom::Error> {
        let mut bytes = Zeroizing::new([0u8; 32]);
        getrandom::fill(bytes.as_mut())?;
        let token = GatewayToken(Zeroizing::new(URL_SAFE_NO_PAD.encode(bytes.as_ref())));
        let key = key(token.expose());
        let launch = Arc::new(Launch {
            context,
            ended: CancellationToken::new(),
        });
        self.lock().insert(key, launch.clone());
        Ok(LaunchRegistration {
            token,
            key,
            ended: launch.ended.clone(),
            launches: Arc::downgrade(self),
        })
    }

    pub(crate) fn resolve(&self, token: &str) -> Option<Arc<Launch>> {
        if token.is_empty() || token.len() > MAX_TOKEN_LEN {
            return None;
        }
        self.lock().get(&key(token)).cloned()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Key, Arc<Launch>>> {
        self.map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn key(token: &str) -> Key {
    Sha256::digest(token.as_bytes()).into()
}

/// Keeps one launch's token valid. Drop it when the CLI process ends: the
/// token stops working and the launch's open sessions close.
pub struct LaunchRegistration {
    token: GatewayToken,
    key: Key,
    ended: CancellationToken,
    launches: Weak<Launches>,
}

impl LaunchRegistration {
    pub fn token(&self) -> &GatewayToken {
        &self.token
    }
}

impl fmt::Debug for LaunchRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchRegistration").finish_non_exhaustive()
    }
}

impl Drop for LaunchRegistration {
    fn drop(&mut self) {
        if let Some(launches) = self.launches.upgrade() {
            launches.lock().remove(&self.key);
        }
        self.ended.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> LaunchContext {
        let (_, state) = watch::channel(CallState {
            mode: Mode::Ask,
            turn: None,
        });
        LaunchContext {
            chat: None,
            project: None,
            cwd: PathBuf::from("/tmp"),
            agent: "claude".into(),
            profile: "default".into(),
            state,
            may_leave_sandbox: false,
        }
    }

    #[test]
    fn a_token_works_until_its_registration_drops() {
        let launches = Arc::new(Launches::default());
        let registration = launches.register(context()).unwrap();
        let token = registration.token().expose().to_owned();
        assert_eq!(token.len(), 43);
        assert!(launches.resolve(&token).is_some());
        let ended = launches.resolve(&token).unwrap().ended.clone();
        drop(registration);
        assert!(launches.resolve(&token).is_none());
        assert!(ended.is_cancelled());
    }

    #[test]
    fn tokens_are_unique_and_never_printed() {
        let launches = Arc::new(Launches::default());
        let a = launches.register(context()).unwrap();
        let b = launches.register(context()).unwrap();
        assert_ne!(a.token(), b.token());
        assert!(!format!("{a:?} {:?}", a.token()).contains(a.token().expose()));
    }

    #[test]
    fn bogus_tokens_resolve_to_nothing() {
        let launches = Arc::new(Launches::default());
        let registration = launches.register(context()).unwrap();
        let token = registration.token().expose();
        for bogus in [
            "",
            &token[..42],
            &format!("{token}x"),
            &"a".repeat(MAX_TOKEN_LEN + 1),
        ] {
            assert!(launches.resolve(bogus).is_none(), "{bogus}");
        }
    }
}

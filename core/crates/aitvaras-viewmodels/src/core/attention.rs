//! Which of the user's devices notifies (D41): the one in use shows what
//! came up, and the others wait a moment before they say it too.
//!
//! - **Asked at that moment.** A device that is about to notify asks the
//!   chat's own device, and that one asks the devices that may use it (D35).
//!   Nobody announces anything, and nothing is stored: not here, not there,
//!   not in the log.
//! - **When in doubt it notifies.** No answer, an old version, a device that
//!   rests, is offline or may not use the chat's device: all count as "not
//!   in use".
//! - **Bounded here.** The device that holds a notification back counts the
//!   time itself, so one that claims to be in use for good delays each
//!   notification once, by [`Pace::hold`].

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use aitvaras_mesh::DeviceId;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::Core;
use crate::remote::devices::DeviceLink;
use crate::remote::wire::{AppMessage, Reply};

#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// How long a device counts as in use after the last input there.
    pub recent: Duration,
    /// How long a notification waits for the user to react elsewhere.
    pub hold: Duration,
    /// How often it asks again meanwhile whether they are still there.
    pub again: Duration,
    /// How long one round of asking may take.
    pub answer: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Pace {
            recent: Duration::from_secs(60),
            hold: Duration::from_secs(120),
            again: Duration::from_secs(10),
            answer: Duration::from_secs(2),
        }
    }
}

/// The last input here while the app was in front. Only the latest, only in
/// memory.
#[derive(Debug, Default)]
pub(crate) struct Attention {
    last: Mutex<Option<Instant>>,
    pace: Mutex<Pace>,
}

impl Attention {
    fn pace(&self) -> Pace {
        *self.pace.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, last: Option<Instant>) {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = last;
    }

    fn in_use(&self) -> bool {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some_and(|last| last.elapsed() < self.pace().recent)
    }
}

impl Core {
    /// The user did something in the app while it was in front.
    pub fn user_is_here(&self) {
        self.attention.set(Some(Instant::now()));
    }

    /// The app isn't in front any more, or the screen went dark.
    pub fn user_left(&self) {
        self.attention.set(None);
    }

    /// Whether there is another device the user could be at.
    pub(crate) fn has_devices(&self) -> bool {
        self.link
            .get()
            .is_some_and(|link| !link.network.pinned().is_empty())
    }

    #[doc(hidden)]
    pub fn set_attention_pace(&self, pace: Pace) {
        *(self.attention.pace.lock()).unwrap_or_else(PoisonError::into_inner) = pace;
    }

    /// How long an agent may be silent before the user hears of it.
    #[doc(hidden)]
    pub fn set_quiet_after(&self, after: Duration) {
        self.chats().set_quiet_after(after);
    }

    /// Returns once this device should notify about a chat that runs on
    /// `owner` (this device when `None`): at once, unless the user is active
    /// on another device that shows the chat, and then when they leave it or
    /// didn't react in time. The caller drops this when the matter is
    /// settled. False when the core closed meanwhile, which this doesn't
    /// keep open.
    pub fn time_to_notify(
        self: &Arc<Self>,
        owner: Option<String>,
    ) -> impl Future<Output = bool> + Send + 'static {
        let core = Arc::downgrade(self);
        let started = Instant::now();
        async move {
            loop {
                let wait = match core.upgrade() {
                    Some(core) => core.hold_back(owner.as_deref(), started).await,
                    None => return false,
                };
                match wait {
                    Some(wait) => tokio::time::sleep(wait).await,
                    None => return true,
                }
            }
        }
    }

    /// How long to wait before asking again; `None`: notify now.
    async fn hold_back(&self, owner: Option<&str>, started: Instant) -> Option<Duration> {
        let pace = self.attention.pace();
        if started.elapsed() >= pace.hold || self.attention.in_use() {
            return None;
        }
        let elsewhere = tokio::time::timeout(pace.answer, self.used_elsewhere(owner));
        if !elsewhere.await.unwrap_or(false) {
            return None;
        }
        Some(pace.again.min(pace.hold.saturating_sub(started.elapsed())))
    }

    async fn used_elsewhere(&self, owner: Option<&str>) -> bool {
        let Some(link) = self.link.get() else {
            return false;
        };
        let me = link.network.local_id();
        let owner = match owner {
            None => return self.another_in_use(None).await,
            Some(hex) => DeviceId::from_hex(hex),
        };
        match owner {
            Some(owner) if owner == me => self.another_in_use(None).await,
            Some(owner) if link.client.link(&owner) == Some(DeviceLink::Online) => matches!(
                link.client.call(owner, &AppMessage::SomeoneThere).await,
                Ok(Reply::InUse { in_use: true })
            ),
            _ => false,
        }
    }

    /// Whether the user is active on a device that may use this one, other
    /// than `except`. Only those can show this device's chats.
    async fn another_in_use(&self, except: Option<DeviceId>) -> bool {
        let Some(link) = self.link.get() else {
            return false;
        };
        let resting = link.network.resting().borrow().clone();
        let mut asked = JoinSet::new();
        for device in link.network.pinned() {
            if Some(device) == except
                || resting.contains(&device)
                || link.client.link(&device) != Some(DeviceLink::Online)
                || !crate::access::may_use(&self.store, device).await
            {
                continue;
            }
            let client = Arc::clone(&link.client);
            asked.spawn(async move {
                matches!(
                    client.call(device, &AppMessage::UserThere).await,
                    Ok(Reply::InUse { in_use: true })
                )
            });
        }
        while let Some(answer) = asked.join_next().await {
            if answer.unwrap_or(false) {
                return true;
            }
        }
        false
    }

    /// `from`, which may use this device, is about to notify about a chat
    /// here.
    pub(crate) async fn serve_someone_there(&self, from: DeviceId) -> Reply {
        // Less than the asker waits, so one silent device doesn't cost the
        // others' answer.
        let within = self.attention.pace().answer * 3 / 4;
        let in_use = self.attention.in_use()
            || tokio::time::timeout(within, self.another_in_use(Some(from)))
                .await
                .unwrap_or(false);
        Reply::InUse { in_use }
    }

    /// The device `from` asks whether the user is active here. Only one whose
    /// chats this device shows gets a yes.
    pub(crate) fn serve_user_there(&self, from: DeviceId) -> Reply {
        let shows = self
            .link
            .get()
            .is_some_and(|link| link.client.allowed(&from) == Some(true));
        Reply::InUse {
            in_use: shows && self.attention.in_use(),
        }
    }
}

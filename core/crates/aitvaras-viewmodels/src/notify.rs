//! The user's notification settings on this device, and which device is in
//! use (D39), applied to everything the core posts, before the app sees it.

use std::sync::{Arc, OnceLock, Weak};

use aitvaras_model::settings::id;
use aitvaras_model::{CardId, CardState, ChatId, Notification, Notifier};
use aitvaras_store::chats::ChatStatus;
use aitvaras_store::{Store, approvals, chats, settings};

use crate::Core;

#[derive(Debug)]
pub(crate) struct ChosenNotifier {
    pub store: Store,
    pub app: Arc<dyn Notifier>,
    /// Set once the core is open; until then nothing is held back.
    pub core: OnceLock<Weak<Core>>,
}

/// Unreadable settings count as on: a card nobody hears of is worse.
fn on(store: &Store, setting: &str) -> bool {
    store
        .read(|conn| settings::value(conn, setting, None))
        .ok()
        .and_then(|value| value.as_bool())
        .unwrap_or(true)
}

/// Whether the notification is about a card that was answered meanwhile. One
/// that can't be read still waits, as far as anyone knows.
fn answered(store: &Store, notification: &Notification) -> bool {
    let Ok(id) = uuid::Uuid::parse_str(&notification.id) else {
        return false;
    };
    matches!(
        store.read(|conn| approvals::get(conn, CardId(id))),
        Ok(Some(card)) if card.state != CardState::Pending
    )
}

/// The chat a "No sign of life" is about, while it shows that.
fn stuck(core: &Core, notification: &Notification) -> Option<ChatId> {
    let chat = notification.chat?;
    let stuck = notification.id.starts_with("stuck-") && core.chats().live(chat).stuck.is_some();
    stuck.then_some(chat)
}

/// Whether a chat that was stuck goes on, or was stopped. One that failed
/// instead is still news, and so is one that can't be read.
fn goes_on(store: &Store, core: &Weak<Core>, chat: ChatId) -> bool {
    let Some(core) = core.upgrade() else {
        return false;
    };
    core.chats().live(chat).stuck.is_none()
        && matches!(
            store.read(|conn| chats::get(conn, chat)),
            Ok(Some(record)) if record.status != ChatStatus::Failed
        )
}

fn post(store: &Store, app: &dyn Notifier, mut notification: Notification) {
    if !on(store, id::NOTIFICATIONS) {
        return;
    }
    notification.silent |= !on(store, id::NOTIFICATIONS_SOUND);
    app.notify(notification);
}

impl Notifier for ChosenNotifier {
    fn notify(&self, notification: Notification) {
        // News about the devices themselves shows on each of them at once:
        // it can be about the very device that claims to be in use.
        let core = self.core.get().and_then(Weak::upgrade);
        let Some(core) = core.filter(|core| notification.chat.is_some() && core.has_devices())
        else {
            return post(&self.store, &*self.app, notification);
        };
        let (store, app) = (self.store.clone(), Arc::clone(&self.app));
        let runtime = core.runtime().clone();
        let when = core.time_to_notify(None);
        let core = Arc::downgrade(&core);
        runtime.spawn(async move {
            let was_stuck = core.upgrade().and_then(|core| stuck(&core, &notification));
            if !when.await {
                return;
            }
            let _ = tokio::task::spawn_blocking(move || {
                let settled = answered(&store, &notification)
                    || was_stuck.is_some_and(|chat| goes_on(&store, &core, chat));
                if !settled {
                    post(&store, &*app, notification);
                }
            })
            .await;
        });
    }
}

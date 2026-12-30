//! The user's notification settings on this device, and which device is in
//! use (D39), applied to everything the core posts, before the app sees it.

use std::sync::{Arc, OnceLock, Weak};

use aitvaras_model::settings::id;
use aitvaras_model::{CardId, CardState, Notification, Notifier};
use aitvaras_store::{Store, approvals, settings};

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
        runtime.spawn(async move {
            if !when.await {
                return;
            }
            let _ = tokio::task::spawn_blocking(move || {
                if !answered(&store, &notification) {
                    post(&store, &*app, notification);
                }
            })
            .await;
        });
    }
}

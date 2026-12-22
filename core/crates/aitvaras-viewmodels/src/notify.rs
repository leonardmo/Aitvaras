//! The user's notification settings on this device, applied to everything
//! the core posts, before the app sees it.

use std::sync::Arc;

use aitvaras_model::settings::id;
use aitvaras_model::{Notification, Notifier};
use aitvaras_store::{Store, settings};

#[derive(Debug)]
pub(crate) struct ChosenNotifier {
    pub store: Store,
    pub app: Arc<dyn Notifier>,
}

impl ChosenNotifier {
    /// Unreadable settings count as on: a card nobody hears of is worse.
    fn on(&self, setting: &str) -> bool {
        self.store
            .read(|conn| settings::value(conn, setting, None))
            .ok()
            .and_then(|value| value.as_bool())
            .unwrap_or(true)
    }
}

impl Notifier for ChosenNotifier {
    fn notify(&self, mut notification: Notification) {
        if !self.on(id::NOTIFICATIONS) {
            return;
        }
        notification.silent |= !self.on(id::NOTIFICATIONS_SOUND);
        self.app.notify(notification);
    }
}

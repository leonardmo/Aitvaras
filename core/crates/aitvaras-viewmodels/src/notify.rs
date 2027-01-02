//! The user's notification settings on this device, and which device is in
//! use (D41), applied to everything the core posts, before the app sees it.

use std::sync::{Arc, OnceLock, Weak};

use aitvaras_model::settings::id;
use aitvaras_model::{CardId, CardState, ChatId, Notification, Notifier};
use aitvaras_store::chats::ChatStatus;
use aitvaras_store::{Change, Store, approvals, chats, settings};
use tokio::sync::broadcast::error::RecvError;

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

/// How a chat was when it said that it got no further: whether it showed so
/// then, and its status. `None` for other news and when it can't be read.
struct Halted {
    chat: ChatId,
    stuck: bool,
    status: ChatStatus,
}

impl Halted {
    fn of(
        store: &Store,
        core: &Weak<Core>,
        notification: &Notification,
        stuck: bool,
    ) -> Option<Self> {
        let chat = notification.chat?;
        if !notification.id.starts_with("stuck-") {
            return None;
        }
        let (still, status) = now(store, core, chat)?;
        let stuck = stuck || still;
        Some(Halted {
            chat,
            stuck,
            status,
        })
    }

    /// Whether the chat went on since, was stopped, archived or deleted. One
    /// that failed instead is still news, and so is one that can't be read.
    fn over(&self, store: &Store, core: &Weak<Core>) -> bool {
        match store.read(|conn| chats::get(conn, self.chat)) {
            Ok(Some(record)) if !record.archived => {
                now(store, core, self.chat).is_some_and(|(stuck, status)| {
                    !stuck && status != ChatStatus::Failed && (self.stuck || status != self.status)
                })
            }
            Ok(_) => true,
            Err(_) => false,
        }
    }
}

/// Whether the chat shows that it is stuck, and its status.
fn now(store: &Store, core: &Weak<Core>, chat: ChatId) -> Option<(bool, ChatStatus)> {
    let record = store.read(|conn| chats::get(conn, chat)).ok()??;
    let stuck = core.upgrade()?.chats().live(chat).stuck.is_some();
    Some((stuck, record.status))
}

fn post(
    store: &Store,
    app: &Arc<dyn Notifier>,
    core: Option<&Weak<Core>>,
    mut notification: Notification,
) {
    if !on(store, id::NOTIFICATIONS) {
        return;
    }
    notification.silent |= !on(store, id::NOTIFICATIONS_SOUND);
    let halted = core.and_then(|core| {
        let halted = Halted::of(store, core, &notification, false)?;
        Some((core, notification.id.clone(), halted))
    });
    app.notify(notification);
    if let Some((core, id, halted)) = halted {
        take_back(core, Arc::clone(app), id, halted);
    }
}

/// Withdraws the notification once its chat got further, like an answered
/// card's. Holds no store, so the core can close meanwhile.
fn take_back(core: &Weak<Core>, app: Arc<dyn Notifier>, id: String, halted: Halted) {
    let Some(running) = core.upgrade() else {
        return;
    };
    let mut changes = running.store().subscribe();
    let core = Weak::clone(core);
    running.runtime().spawn(async move {
        let halted = Arc::new(halted);
        loop {
            let Some(running) = core.upgrade() else {
                return;
            };
            let (store, of, halted) = (running.store().clone(), core.clone(), Arc::clone(&halted));
            drop(running);
            let over = tokio::task::spawn_blocking(move || halted.over(&store, &of));
            if over.await.unwrap_or(true) {
                return app.withdraw(&id);
            }
            loop {
                match changes.recv().await {
                    Ok(Change::Chats) | Err(RecvError::Lagged(_)) => break,
                    Ok(_) => {}
                    Err(RecvError::Closed) => return,
                }
            }
        }
    });
}

impl Notifier for ChosenNotifier {
    fn withdraw(&self, id: &str) {
        self.app.withdraw(id);
    }

    fn notify(&self, notification: Notification) {
        // News about the devices themselves shows on each of them at once:
        // it can be about the very device that claims to be in use.
        let core = self.core.get().and_then(Weak::upgrade);
        let Some(core) = core.filter(|core| notification.chat.is_some() && core.has_devices())
        else {
            return post(&self.store, &self.app, self.core.get(), notification);
        };
        let (store, app) = (self.store.clone(), Arc::clone(&self.app));
        let runtime = core.runtime().clone();
        let when = core.time_to_notify(None);
        // Read at once: the chat may go on before the rest is.
        let stuck = notification
            .chat
            .is_some_and(|chat| core.chats().live(chat).stuck.is_some());
        let core = Arc::downgrade(&core);
        runtime.spawn(async move {
            let (read, of) = (store.clone(), core.clone());
            let before = tokio::task::spawn_blocking(move || {
                let halted = Halted::of(&read, &of, &notification, stuck);
                (notification, halted)
            });
            let Ok((notification, halted)) = before.await else {
                return;
            };
            if !when.await {
                return;
            }
            let _ = tokio::task::spawn_blocking(move || {
                let settled = answered(&store, &notification)
                    || halted.is_some_and(|halted| halted.over(&store, &core));
                if !settled {
                    post(&store, &app, Some(&core), notification);
                }
            })
            .await;
        });
    }
}

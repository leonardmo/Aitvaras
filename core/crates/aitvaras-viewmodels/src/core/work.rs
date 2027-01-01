//! Whether this device is needed right now, for an app whose system slows
//! down what isn't in front (macOS naps it, and the core with it).

use std::sync::Arc;
use std::time::Duration;

use aitvaras_contain::supervised;
use aitvaras_store::Change;
use tokio::sync::{broadcast, watch};

use super::{Core, CoreError};
use crate::subscription::Subscription;

/// Looks again at least this often while it is needed, so an end that
/// nothing announced (an abandoned sign-in) counts too.
const LOOK_AGAIN: Duration = Duration::from_secs(60);

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait WorkListener: Send + Sync {
    /// Called with the first answer and then with every change.
    fn on_work(&self, needed: bool);
}

impl Core {
    /// Told when other devices open or close chats here.
    pub(crate) fn served(&self) -> &watch::Sender<()> {
        &self.served
    }

    /// Whether something here would suffer if the app were slowed down:
    /// what [`Core::idle`] counts, or a chat of this device that another one
    /// has open.
    fn is_needed(&self) -> Result<bool, CoreError> {
        let watched = self
            .link
            .get()
            .and_then(|link| link.host.as_ref())
            .is_some_and(|host| host.is_watched());
        Ok(watched || !self.idle()?)
    }

    /// Tells `listener` whether this device is needed. The app keeps its
    /// system from slowing it down meanwhile, and only then.
    pub fn subscribe_work(self: &Arc<Self>, listener: Arc<dyn WorkListener>) -> Subscription {
        let core = Arc::downgrade(self);
        let store = self.store.clone();
        // Before the first look, so nothing in between is missed.
        let commands = self.commands.subscribe();
        let logins = self.logins.watch();
        let served = self.served.subscribe();
        // Kept over a restart after a panic: only changes are told.
        let told = Arc::new(std::sync::Mutex::new(None));
        Subscription::from_task(self.runtime.spawn(supervised(move || {
            let (core, listener, told) = (core.clone(), listener.clone(), told.clone());
            let mut changes = store.subscribe();
            let (mut commands, mut logins, mut served) =
                (commands.clone(), logins.clone(), served.clone());
            async move {
                loop {
                    let looked = core.clone();
                    let needed = tokio::task::spawn_blocking(move || {
                        // One that can't be read doesn't hold the app.
                        looked
                            .upgrade()
                            .map(|core| core.is_needed().unwrap_or(false))
                    })
                    .await;
                    let needed = match needed {
                        Ok(Some(needed)) => needed,
                        Ok(None) => return,
                        Err(_) => false,
                    };
                    let news = {
                        let mut told = aitvaras_contain::lock(&told);
                        told.replace(needed) != Some(needed)
                    };
                    if news {
                        listener.on_work(needed);
                    }
                    let again = async {
                        if needed {
                            tokio::time::sleep(LOOK_AGAIN).await;
                        } else {
                            std::future::pending::<()>().await;
                        }
                    };
                    tokio::select! {
                        () = again => {}
                        () = chats_changed(&mut changes) => {}
                        () = changed(&mut commands) => {}
                        () = changed(&mut logins) => {}
                        () = changed(&mut served) => {}
                    }
                }
            }
        })))
    }
}

async fn changed<T>(source: &mut watch::Receiver<T>) {
    if source.changed().await.is_err() {
        std::future::pending().await
    }
}

async fn chats_changed(changes: &mut broadcast::Receiver<Change>) {
    loop {
        match changes.recv().await {
            Ok(Change::Chats) | Err(broadcast::error::RecvError::Lagged(_)) => return,
            Ok(_) => {}
            Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
        }
    }
}

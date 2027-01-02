//! Capabilities (D5): what the operating system can do and the core can't,
//! defined here as traits and implemented by each app (Swift on the Mac,
//! Kotlin on Android). The core calls them without knowing the platform.
//!
//! The first one is [`Notifier`]; calendar, mail, secrets and the rest follow
//! the same pattern in M1.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Posts a system notification. Implementations decide whether to show it
/// right now (for example, not while the app is in front) and must return
/// quickly; they are called from a core thread.
pub trait Notifier: Send + Sync + fmt::Debug {
    fn notify(&self, notification: Notification);

    /// Takes back what was posted under this ID: it no longer says anything.
    fn withdraw(&self, _id: &str) {}
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    /// Stable per subject, so a later notification replaces an earlier one.
    pub id: String,
    pub title: String,
    pub body: String,
    pub kind: NotificationKind,
    /// The chat it's about: a device that shows it now stays quiet.
    #[serde(default)]
    pub chat: Option<crate::ChatId>,
    /// The user turned the sound off here.
    #[serde(default)]
    pub silent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotificationKind {
    /// Something waits for the user (an approval card).
    NeedsYou,
    /// Something finished or changed; informational.
    Notice,
}

/// A notifier that drops everything, for peers without notifications.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoNotifier;

impl Notifier for NoNotifier {
    fn notify(&self, _notification: Notification) {}
}

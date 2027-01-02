//! The messages kept here that can't reach their chat any more: its project,
//! the chat or its device is gone (pages.md, "Activity"). They stay until the
//! user deletes them. What decides that is in `remote::outbox`.

use std::sync::Arc;

use aitvaras_store::turns::{self, Outgoing};
use aitvaras_store::{Change, Store, StoreError};
use serde::{Deserialize, Serialize};

use crate::access::plain_name;
use crate::core::Core;
use crate::error::CoreError;
use crate::remote::outbox::gone_words;
use crate::subscription::{Screen, Subscription};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct UndeliveredRow {
    pub id: String,
    /// What the user wrote, for Copy. Empty when it was only files.
    pub text: String,
    /// "For “Garden” on Home server: the chat was deleted or moved".
    pub line: String,
    /// How many files it has with it. They go with Delete.
    pub files: u32,
    pub at_ms: i64,
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait UndeliveredListener: Send + Sync {
    /// The whole list, the newest first: it is short and changes rarely.
    fn on_undelivered(&self, messages: Vec<UndeliveredRow>);
}

fn row(message: Outgoing) -> Option<UndeliveredRow> {
    let why = gone_words(message.gone?);
    let device = match &message.device_name {
        Some(name) => plain_name(name),
        None => "another device".into(),
    };
    let chat = match &message.chat_title {
        Some(title) => format!("“{title}”"),
        None => "a chat".into(),
    };
    Some(UndeliveredRow {
        id: message.id.to_string(),
        text: message.text,
        line: format!("For {chat} on {device}: {why}"),
        files: u32::try_from(message.attachments.len()).unwrap_or(u32::MAX),
        at_ms: message.created_ms,
    })
}

struct UndeliveredScreen(Arc<dyn UndeliveredListener>);

impl Screen for UndeliveredScreen {
    type Request = ();
    type State = Vec<UndeliveredRow>;
    type Patch = Vec<UndeliveredRow>;

    fn cares(&self, change: Change) -> bool {
        change == Change::Undelivered
    }

    fn update(
        &mut self,
        store: &Store,
        _request: &(),
        previous: Option<&Self::State>,
        _changes: &[Change],
    ) -> Result<(Self::State, Vec<Self::Patch>), StoreError> {
        let rows: Vec<_> = store
            .read(turns::undelivered)?
            .into_iter()
            .filter_map(row)
            .collect();
        let patches = match previous {
            Some(previous) if *previous == rows => Vec::new(),
            _ => vec![rows.clone()],
        };
        Ok((rows, patches))
    }

    fn deliver(&self, patches: Vec<Self::Patch>) {
        if let Some(rows) = patches.into_iter().last() {
            self.0.on_undelivered(rows);
        }
    }
}

impl Core {
    /// The messages that couldn't be delivered from this device.
    pub fn subscribe_undelivered(&self, listener: Arc<dyn UndeliveredListener>) -> Subscription {
        self.small_screen(UndeliveredScreen(listener))
    }

    /// Deletes one of them, with its files.
    pub async fn delete_undelivered(&self, id: &str) -> Result<(), CoreError> {
        let id = id.parse().map_err(|_| CoreError::not_found("message"))?;
        self.remote_client()?.delete_undelivered(id).await
    }
}

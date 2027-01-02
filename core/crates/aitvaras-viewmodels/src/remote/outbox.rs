//! Messages for a chat another device runs, kept here while that device is
//! offline (chat.md, "Queue"): "Queued, delivers when ‹device› is online".
//!
//! They wait in this device's store and go out in order once the device is
//! back. Each carries its ID, and the owner records it in the same write
//! that starts or queues the turn, so a resend after a lost reply never
//! sends twice. The chat's transcript shows them after the owner's own
//! queue.

use aitvaras_contain::{Caught, lock};
use std::sync::{Arc, Mutex};

use aitvaras_mesh::DeviceId;
use aitvaras_model::ChatId;
use aitvaras_store::turns::{self, Outgoing};
use aitvaras_store::{Change, Store, StoreError};
use tokio::sync::broadcast;

use crate::error::CoreError;
use crate::remote::client::RemoteClient;
use crate::remote::devices::DeviceLink;
use crate::remote::wire::{Action, Reply};
use crate::transcript::{TranscriptLive, TranscriptPatch};
use crate::turn_flow::{QueuedMessage, SendTiming, TurnAction};

async fn read<T: Send + 'static>(
    store: &Store,
    f: impl FnOnce(&rusqlite::Connection) -> Result<T, StoreError> + Send + 'static,
) -> Result<T, CoreError> {
    let store = store.clone();
    tokio::task::spawn_blocking(move || store.read(f))
        .await
        .map_err(|e| CoreError::from(Caught::from(e)))?
        .map_err(CoreError::from)
}

async fn waiting(
    store: &Store,
    device: DeviceId,
    chat: Option<ChatId>,
) -> Result<Vec<Outgoing>, CoreError> {
    let device = device.to_hex();
    read(store, move |conn| turns::outbox(conn, &device, chat)).await
}

/// Whether messages wait that still go out: a new one gets in line.
pub(super) async fn behind(
    store: &Store,
    device: DeviceId,
    chat: ChatId,
) -> Result<bool, CoreError> {
    let kept = waiting(store, device, Some(chat)).await?;
    Ok(kept.iter().any(|message| !message.undelivered))
}

/// Whether the owner's answer is final: the chat's project was deleted, so
/// it takes no messages any more. A project doesn't come back.
fn project_gone(error: &CoreError) -> bool {
    *error == CoreError::not_found("project")
}

/// When a kept message goes to the agent. It never stops a turn: the user
/// didn't see the one that runs by then.
pub(super) fn kept_timing(message: &Outgoing) -> SendTiming {
    if message.after_turn {
        SendTiming::AfterTurn
    } else {
        SendTiming::IntoTurn
    }
}

impl RemoteClient {
    /// Sends `text` to `chat` on `device`, or keeps it here when the device
    /// is offline or older messages for the chat still wait.
    pub(crate) async fn send_or_keep(
        &self,
        device: DeviceId,
        chat: ChatId,
        text: &str,
        timing: SendTiming,
    ) -> Result<(), CoreError> {
        let behind = behind(self.store(), device, chat).await?;
        if self.link(&device) == Some(DeviceLink::Online) && !behind {
            return match self
                .act(
                    device,
                    Action::SendMessage {
                        chat: chat.to_string(),
                        text: text.to_owned(),
                        timing,
                    },
                )
                .await?
            {
                Reply::Done => Ok(()),
                _ => Err(CoreError::Unreachable {
                    message: "The other device gave an unexpected answer.".into(),
                }),
            };
        }
        if !self.paired().contains(&device) {
            return Err(CoreError::not_found("device"));
        }
        // Kept only if the owner would take it: one it refuses would hold
        // up every message behind it.
        let text = text.trim();
        if text.is_empty() {
            return Err(CoreError::Invalid {
                message: "The message is empty.".into(),
            });
        }
        if text.len() > aitvaras_chat::MAX_MESSAGE_BYTES {
            return Err(CoreError::Invalid {
                message: format!(
                    "Messages can be at most {} KB.",
                    aitvaras_chat::MAX_MESSAGE_BYTES / 1024
                ),
            });
        }
        let (device, text) = (device.to_hex(), text.to_owned());
        let after_turn = timing == SendTiming::AfterTurn;
        self.store()
            .write(move |ctx| turns::outbox_add(ctx, &device, chat, &text, after_turn))
            .await?;
        // The device may be back already, still taking the older ones.
        self.kick.notify_one();
        Ok(())
    }

    /// Persists an attachment message behind older sends or while offline.
    pub(super) async fn keep_attachments(
        &self,
        core: &crate::Core,
        device: DeviceId,
        chat: ChatId,
        text: String,
        ids: Vec<uuid::Uuid>,
        timing: SendTiming,
    ) -> Result<(), CoreError> {
        if !self.paired().contains(&device) {
            return Err(CoreError::not_found("device"));
        }
        let id = uuid::Uuid::new_v4();
        let store = core.chats().attachments().clone();
        let held = store.clone();
        let attachments = ids.clone();
        let path = store.outbox_dir(id);
        let result = async {
            super::attachments::on_disk(move || {
                held.keep_outgoing(id, &attachments)
                    .map_err(|error| CoreError::Storage {
                        message: error.to_string(),
                    })
            })
            .await?;
            let device = device.to_hex();
            let held_ids = ids.clone();
            self.store()
                .write(move |ctx| {
                    let after_turn = timing == SendTiming::AfterTurn;
                    turns::outbox_add_with(ctx, &device, chat, id, &text, &held_ids, after_turn)
                })
                .await?;
            Ok::<_, CoreError>(())
        }
        .await;
        if result.is_err() {
            let _ = tokio::fs::remove_dir_all(path).await;
        }
        result?;
        super::attachments::discard_staged(store, ids).await;
        self.kick.notify_one();
        Ok(())
    }

    async fn remove_kept(&self, message: &Outgoing) -> Result<(), CoreError> {
        let (chat, id) = (message.chat, message.id);
        self.store()
            .write(move |ctx| turns::outbox_remove(ctx, chat, id))
            .await?;
        if !message.attachments.is_empty()
            && let Some(core) = self.core.upgrade()
        {
            let _ = tokio::fs::remove_dir_all(core.chats().attachments().outbox_dir(id)).await;
        }
        Ok(())
    }

    /// A queue action on a message that waits here: Delete removes it;
    /// the others need the device. None when `action` isn't about a
    /// message kept here.
    pub(crate) async fn kept_action(
        &self,
        device: DeviceId,
        chat: ChatId,
        action: &TurnAction,
    ) -> Option<Result<(), CoreError>> {
        let id = match action {
            TurnAction::HoldQueued { id }
            | TurnAction::ReleaseQueued { id }
            | TurnAction::SaveQueued { id, .. }
            | TurnAction::DeleteQueued { id }
            | TurnAction::SendQueuedNow { id }
            | TurnAction::SendQueuedIntoTurn { id } => id.parse::<uuid::Uuid>().ok()?,
            _ => return None,
        };
        let kept = match waiting(self.store(), device, Some(chat)).await {
            Ok(kept) => kept,
            Err(error) => return Some(Err(error)),
        };
        let message = kept.iter().find(|k| k.id == id)?;
        if !matches!(action, TurnAction::DeleteQueued { .. }) {
            if message.undelivered {
                return Some(Err(CoreError::Invalid {
                    message: "This message can't be delivered: the chat's project was deleted. \
                              You can delete it."
                        .into(),
                }));
            }
            let name = self.name(&device);
            let until = if self.allowed(&device) == Some(false) {
                format!("you allow this device to use {name}")
            } else {
                format!("{name} is online")
            };
            return Some(Err(CoreError::Invalid {
                message: format!("This message waits here until {until}. You can delete it."),
            }));
        }
        let removed = self.remove_kept(message).await;
        // The ones behind it may go now.
        self.kick.notify_one();
        Some(removed)
    }

    /// Delivers what waits for `device`, chat by chat in order. Stops a
    /// chat's messages at the first that doesn't go through, so none
    /// overtakes another; the rest wait for the next round. One whose
    /// project was deleted there stays as not delivered.
    pub(crate) async fn deliver_kept(self: &Arc<Self>, device: DeviceId) {
        let Ok(all) = waiting(self.store(), device, None).await else {
            return;
        };
        let mut stuck: Vec<ChatId> = Vec::new();
        for message in all {
            if message.undelivered || stuck.contains(&message.chat) {
                continue;
            }
            let sent = if message.attachments.is_empty() {
                self.act(
                    device,
                    Action::DeliverQueued {
                        chat: message.chat.to_string(),
                        id: message.id.to_string(),
                        text: message.text.clone(),
                        timing: kept_timing(&message),
                    },
                )
                .await
                .map(|_| ())
            } else {
                self.deliver_attachments(device, &message).await
            };
            match sent {
                Ok(()) => {
                    let _ = self.remove_kept(&message).await;
                }
                // Gone again: everything waits for the next round.
                Err(CoreError::Unreachable { .. })
                    if self.link(&device) != Some(DeviceLink::Online) =>
                {
                    return;
                }
                Err(error) if project_gone(&error) => {
                    let (chat, id) = (message.chat, message.id);
                    let _ = self
                        .store()
                        .write(move |ctx| turns::outbox_give_up(ctx, chat, id))
                        .await;
                }
                // Refused there (including an older peer that cannot open
                // the action): only this chat's messages wait.
                Err(_) => stuck.push(message.chat),
            }
        }
    }
}

/// The remote transcript's patches with this device's kept messages added
/// to its queue, so the composer shows both.
pub(crate) struct KeptMerge {
    client: Arc<RemoteClient>,
    device: DeviceId,
    chat: ChatId,
    state: Mutex<MergeState>,
}

#[derive(Default)]
struct MergeState {
    /// The owner's last live state, as it sent it.
    live: Option<TranscriptLive>,
    kept: Vec<QueuedMessage>,
}

impl MergeState {
    fn merged(&self) -> TranscriptLive {
        let mut live = self.live.clone().unwrap_or(TranscriptLive {
            state: crate::chats::ChatState::Seen,
            context: None,
            queue: Vec::new(),
            workers: Vec::new(),
            proposals: Vec::new(),
            queue_paused: false,
            automation_paused: false,
            stop: None,
            next_wakeup_ms: None,
            reviewing: Vec::new(),
            servers: Vec::new(),
            handover: None,
            sessions: Vec::new(),
            quiet_since_ms: None,
            suggestions: Vec::new(),
            review: None,
            review_offer: None,
        });
        live.queue.extend(self.kept.iter().cloned());
        if !live.queue.is_empty() {
            live.suggestions.clear();
            live.review_offer = None;
        }
        live
    }

    /// One of the owner's patches: its live state, in a `Live` patch or a
    /// `Reset`, gets the kept messages added.
    fn owner_patch(&mut self, patch: &mut TranscriptPatch) {
        match patch {
            TranscriptPatch::Live { live } | TranscriptPatch::Reset { live, .. } => {
                self.live = Some(live.clone());
                *live = self.merged();
            }
            _ => {}
        }
    }
}

impl KeptMerge {
    pub(crate) fn new(client: Arc<RemoteClient>, device: DeviceId, chat: ChatId) -> Arc<Self> {
        Arc::new(KeptMerge {
            client,
            device,
            chat,
            state: Mutex::new(MergeState::default()),
        })
    }

    /// The owner's batch, with the kept messages in each live state.
    pub(crate) fn owner_batch(
        &self,
        mut patches: Vec<TranscriptPatch>,
        deliver: impl Fn(Vec<TranscriptPatch>),
    ) {
        let mut state = lock(&self.state);
        for patch in &mut patches {
            state.owner_patch(patch);
        }
        deliver(patches);
    }

    /// Follows the kept messages and sends a live state when they change.
    /// Runs until the subscription ends.
    pub(crate) async fn follow(&self, deliver: impl Fn(Vec<TranscriptPatch>)) {
        let mut changes = self.client.store().subscribe();
        loop {
            self.refresh(&deliver).await;
            loop {
                match changes.recv().await {
                    Ok(Change::Chat(chat)) if chat == self.chat => break,
                    Err(broadcast::error::RecvError::Lagged(_)) => break,
                    Err(broadcast::error::RecvError::Closed) => return,
                    Ok(_) => {}
                }
            }
        }
    }

    async fn refresh(&self, deliver: &impl Fn(Vec<TranscriptPatch>)) {
        let Ok(kept) = waiting(self.client.store(), self.device, Some(self.chat)).await else {
            return;
        };
        let name = self.client.name(&self.device);
        let kept: Vec<QueuedMessage> = kept
            .into_iter()
            .map(|k| QueuedMessage {
                id: k.id.to_string(),
                text: k.text,
                held: false,
                waiting_on: Some(name.clone()),
                undelivered: k.undelivered,
                into_turn: false,
                fits_turn: false,
                // It never waits on a card: it isn't there yet.
                files: 0,
            })
            .collect();
        let mut state = lock(&self.state);
        if state.kept == kept {
            return;
        }
        state.kept = kept;
        deliver(vec![TranscriptPatch::Live {
            live: state.merged(),
        }]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chats::ChatState;

    fn live(queue: &[&str]) -> TranscriptLive {
        TranscriptLive {
            state: ChatState::Running,
            context: None,
            queue: queue
                .iter()
                .map(|text| QueuedMessage {
                    id: (*text).to_owned(),
                    text: (*text).to_owned(),
                    held: false,
                    waiting_on: None,
                    undelivered: false,
                    into_turn: false,
                    fits_turn: false,
                    files: 0,
                })
                .collect(),
            workers: Vec::new(),
            proposals: Vec::new(),
            queue_paused: false,
            automation_paused: false,
            stop: None,
            next_wakeup_ms: None,
            reviewing: Vec::new(),
            servers: Vec::new(),
            handover: None,
            sessions: Vec::new(),
            quiet_since_ms: None,
            suggestions: Vec::new(),
            review: None,
            review_offer: None,
        }
    }

    fn texts(live: &TranscriptLive) -> Vec<&str> {
        live.queue.iter().map(|q| q.text.as_str()).collect()
    }

    /// Review of #216: the owner's `Reset` (a resubscription, a new
    /// window) carries its live state too. The kept messages stay after it.
    #[test]
    fn kept_messages_stay_after_the_owners_reset() {
        let mut state = MergeState {
            live: None,
            kept: live(&["kept"]).queue,
        };
        let mut reset = TranscriptPatch::Reset {
            rows: Vec::new(),
            total: 0,
            newer: 0,
            live: live(&["theirs"]),
            streaming: None,
        };
        state.owner_patch(&mut reset);
        let TranscriptPatch::Reset { live: merged, .. } = &reset else {
            unreachable!()
        };
        assert_eq!(texts(merged), ["theirs", "kept"]);

        let mut update = TranscriptPatch::Live { live: live(&[]) };
        state.owner_patch(&mut update);
        let TranscriptPatch::Live { live: merged } = &update else {
            unreachable!()
        };
        assert_eq!(texts(merged), ["kept"]);
    }
}

//! Messages into the running turn (chat.md, "A message into the running
//! turn").
//!
//! Such a message is stored in the chat's queue first, marked for the turn,
//! and stays there until the agent says it read it: one write then takes it
//! out and stores its row. So a crash at any moment leaves it in the queue or
//! in the transcript, never in both and never in neither.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use aitvaras_agents::{Agent, AttachmentRef, Feature, InputId, TurnInput};
use aitvaras_model::ChatId;
use aitvaras_store::chats::ChatRecord;
use tokio::sync::OwnedMutexGuard;
use uuid::Uuid;

use super::flow::{Attaching, Opening, TurnStart};
use super::{ChatError, ChatService, Session, agent_title, lock};
use crate::parse_agent;

/// How long the agent has to take a message.
const TAKES: Duration = Duration::from_secs(15);

/// A message the running agent was given and hasn't read.
pub(super) struct Steered {
    text: String,
    attachments: Vec<AttachmentRef>,
}

/// Whether the chat's running turn takes messages: one runs, its agent can,
/// and the next message isn't meant for another agent.
pub fn takes_messages(record: &ChatRecord) -> bool {
    record.status.is_active()
        && !record.switch_pending()
        && parse_agent(record.running_agent())
            .is_ok_and(|kind| kind.capabilities().is_native(Feature::Steering))
}

/// Whether the running turn takes this message. A command needs a turn of its
/// own.
pub(super) fn takes(record: &ChatRecord, text: &str) -> bool {
    takes_messages(record) && !text.trim_start().starts_with('/')
}

impl ChatService {
    /// Gives the running turn the messages that wait for it, in order. What
    /// the agent can't take yet is tried again as the turn goes on.
    pub(super) async fn hand_over(&self, session: &Arc<Session>) {
        let _steering = session.steering.lock().await;
        let chat = session.chat;
        loop {
            // Read again for each: the turn's end and an edit both wait for
            // the lock, a message can come at any time.
            session.steer_waits.store(false, Ordering::SeqCst);
            let Ok(record) = self.record(chat).await else {
                return;
            };
            if !takes_messages(&record) || record.automation_paused {
                return;
            }
            let Ok(queue) = self.queue(chat).await else {
                return;
            };
            let next = queue
                .into_iter()
                .take_while(|message| message.into_turn && !message.held)
                .find(|message| !lock(&session.steered).contains_key(&InputId(message.id)));
            let Some(message) = next else {
                return;
            };
            session.steer_waits.store(true, Ordering::SeqCst);
            let Some(agent) = session.agent() else {
                return;
            };
            let id = InputId(message.id);
            let mut input = TurnInput::text(id, message.text.clone());
            input.attachments = self
                .attachments()
                .for_agent(record.id, &message.attachments);
            lock(&session.steered).insert(
                id,
                Steered {
                    text: message.text,
                    attachments: message.attachments,
                },
            );
            match tokio::time::timeout(TAKES, agent.steer(input)).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => {
                    lock(&session.steered).remove(&id);
                    return;
                }
                // It may have it, so it isn't sent again while this agent runs.
                Err(_) => return,
            }
        }
    }

    /// The agent read a message inside the running turn: it moves from the
    /// queue into the transcript, in one write.
    pub(super) async fn joined(&self, session: &Session, input: InputId) {
        let mut state = session.state.lock().await;
        let Some(message) = lock(&session.steered).remove(&input) else {
            return;
        };
        state
            .transcript
            .user_joined(input, message.text, message.attachments);
        state.read.push(input.0);
        // A write that fails is done again with the next one.
        let _ = self.flush(session, &mut state).await;
    }

    /// Takes a queued message back from the running agent, before the user
    /// changes or deletes it. The guard keeps it from being handed over again
    /// meanwhile. Fails when the agent has it already.
    pub(super) async fn take_back(
        &self,
        chat: ChatId,
        id: Uuid,
    ) -> Result<Option<OwnedMutexGuard<()>>, ChatError> {
        let Some(session) = lock(&self.sessions).get(&chat).cloned() else {
            return Ok(None);
        };
        let steering = Arc::clone(&session.steering).lock_owned().await;
        let input = InputId(id);
        if !lock(&session.steered).contains_key(&input) {
            return Ok(Some(steering));
        }
        let taken = match session.agent() {
            Some(agent) => agent.take_back(input).await,
            None => true,
        };
        if !taken {
            return Err(ChatError::Invalid(format!(
                "{} already has this message.",
                agent_title(session.kind)
            )));
        }
        lock(&session.steered).remove(&input);
        session.steer_waits.store(true, Ordering::SeqCst);
        Ok(Some(steering))
    }

    /// The turn ended without the agent reading everything it was given. A
    /// CLI that goes on with such a message by itself does so in a turn like
    /// any other of the user's. If none may start now, the process ends, and
    /// the message waits in the queue with the rest. The caller holds
    /// `sending` and `steering`.
    pub(super) async fn go_on_with_carried(
        self: &Arc<Self>,
        session: &Arc<Session>,
        agent: &Arc<dyn Agent>,
        may_start: bool,
    ) {
        let carried = std::mem::take(&mut *lock(&session.carried));
        lock(&session.steered).retain(|id, _| carried.contains(id));
        let first = carried
            .into_iter()
            .find(|id| lock(&session.steered).contains_key(id));
        let Some(first) = first else {
            return;
        };
        if session
            .agent()
            .is_none_or(|current| !Arc::ptr_eq(&current, agent))
        {
            return;
        }
        if may_start && self.start_carried(session, first).await {
            return;
        }
        let _launching = session.launching.lock().await;
        self.detach(session).await;
    }

    async fn start_carried(self: &Arc<Self>, session: &Arc<Session>, input: InputId) -> bool {
        let chat = session.chat;
        let Ok(record) = self.record(chat).await else {
            return false;
        };
        if record.automation_paused
            || record.archived
            || record.switch_pending()
            || lock(&self.queue_holds).contains(&chat)
            || self.launch_changed(session, &record).await
        {
            return false;
        }
        let Some(message) = lock(&session.steered).remove(&input) else {
            return false;
        };
        let start = TurnStart {
            dequeue: Some(input.0),
            from_user: true,
            attachments: Attaching::Committed(message.attachments),
            carried: true,
            ..TurnStart::default()
        };
        self.start_idle_turn(
            Arc::clone(session),
            record,
            message.text,
            Opening::User,
            start,
            false,
        )
        .await
        .is_ok()
    }
}

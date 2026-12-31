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
use aitvaras_store::chats::{self, ChatRecord};
use aitvaras_store::turns;
use tokio::sync::OwnedMutexGuard;
use uuid::Uuid;

use super::flow::{Attaching, Opening, TurnStart};
use super::{ChatError, ChatService, Session, agent_title, lock};
use crate::parse_agent;

/// How long the agent has to take a message.
const TAKES: Duration = Duration::from_secs(15);

/// A message the running agent was given and hasn't read.
pub(super) struct Steered {
    /// Its place in the queue. The agent knows it by another ID, a new one
    /// each time it is given: Claude Code drops a message whose ID it has
    /// seen before, also one it gave back.
    message: Uuid,
    text: String,
    attachments: Vec<AttachmentRef>,
    /// The agent read it. It stays here until the write that takes it out of
    /// the queue is done, so it is never handed over again in between.
    pub(super) read: bool,
}

impl ChatService {
    /// Whether the chat's running turn takes messages: one runs, its agent
    /// can, and the next message isn't meant for another agent or model, for
    /// the sandbox this turn runs outside of, or for a local model without
    /// web access (a restricted chat).
    pub fn takes_messages(&self, record: &ChatRecord) -> bool {
        record.status.is_active()
            && !record.switch_pending()
            && parse_agent(record.running_agent())
                .is_ok_and(|kind| kind.capabilities().is_native(Feature::Steering))
            && lock(&self.sessions).get(&record.id).is_none_or(|session| {
                // By the clock too: the change is stored a moment later.
                let inside = record.sandboxed() || record.full_access_ended(self.store.now_ms());
                // None between two processes: the next one starts with what
                // is picked now.
                let mode = *lock(&session.launched);
                mode.is_none_or(|mode| {
                    *lock(&session.launched_model) == Some(record.running_model())
                        && (mode.sandboxed() || !inside)
                        && session.may_get(record.mark)
                })
            })
    }

    /// Whether the running turn takes this message. A command needs a turn of
    /// its own.
    pub fn takes(&self, record: &ChatRecord, text: &str) -> bool {
        self.takes_messages(record) && !text.trim_start().starts_with('/')
    }

    /// "Send in between": the running turn gets a message that waits for its
    /// end. Nothing happens when the turn is over or being stopped by now: the
    /// message goes out next, or waits in the paused queue.
    pub async fn send_queued_into_turn(
        self: &Arc<Self>,
        chat: ChatId,
        id: Uuid,
    ) -> Result<(), ChatError> {
        let record = self.record(chat).await?;
        let queue = self.queue(chat).await?;
        let Some(queued) = queue.into_iter().find(|queued| queued.id == id) else {
            return Ok(());
        };
        if queued.held {
            return Err(ChatError::Invalid(
                "Finish editing the message first.".into(),
            ));
        }
        if !record.status.is_active() {
            return Ok(());
        }
        if !self.takes(&record, &queued.text) {
            return Err(ChatError::Invalid(
                "The agent can't take this message now. It goes out when the turn is done.".into(),
            ));
        }
        let session = lock(&self.sessions).get(&chat).cloned();
        self.store
            .write(move |ctx| {
                super::flow::queue_is_mutable(ctx, chat)?;
                // Stop says so before it writes its pause, and the chat still
                // counts as active until the CLI has stopped. A turn that
                // Continue began while the chat is paused isn't meant.
                if session.is_some_and(|session| lock(&session.pulse).outage.stopped) {
                    return Ok(());
                }
                // In the write: a stopped turn has let go of its messages,
                // and none goes into a later one by itself.
                let now = chats::get(ctx.conn(), chat)?;
                if !now.is_some_and(|record| record.status.is_active()) {
                    return Ok(());
                }
                if turns::join_turn(ctx, chat, id)?
                    && (turns::queue_paused(ctx.conn(), chat)?
                        || chats::get(ctx.conn(), chat)?.is_some_and(|r| r.automation_paused))
                {
                    // The user's own message lets the chat go on, as any other.
                    turns::pause_automation(ctx, chat, false)?;
                }
                Ok(())
            })
            .await?;
        self.kick_queue(chat);
        Ok(())
    }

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
            if !self.takes_messages(&record) || record.automation_paused {
                return;
            }
            // Before the queue is read: a message the agent reads meanwhile
            // leaves the queue first and this list after.
            let given: Vec<Uuid> = lock(&session.steered)
                .values()
                .map(|given| given.message)
                .collect();
            let Ok(queue) = self.queue(chat).await else {
                return;
            };
            let next = queue
                .into_iter()
                .take_while(|message| message.into_turn && !message.held)
                .find(|message| !given.contains(&message.id));
            let Some(message) = next else {
                return;
            };
            session.steer_waits.store(true, Ordering::SeqCst);
            // As before a turn: nothing of a restricted chat goes to a model
            // that doesn't count as local now.
            if self.check_turn(session).await.is_err() {
                return;
            }
            let Some(agent) = session.agent() else {
                return;
            };
            let id = InputId(self.input_ids.new_uuid());
            let mut input = TurnInput::text(id, message.text.clone());
            input.attachments = self
                .attachments()
                .for_agent(record.id, &message.attachments);
            lock(&session.steered).insert(
                id,
                Steered {
                    message: message.id,
                    text: message.text,
                    attachments: message.attachments,
                    read: false,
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
        let (id, text, attachments) = match lock(&session.steered).get_mut(&input) {
            Some(message) if !message.read => {
                message.read = true;
                (
                    message.message,
                    message.text.clone(),
                    message.attachments.clone(),
                )
            }
            _ => return,
        };
        state.transcript.user_joined(input, text, attachments);
        state.read.push(id);
        // A write that fails is done again with the next one. Until then the
        // message is still in the queue, and known as read.
        if self.flush(session, &mut state).await.is_ok() {
            lock(&session.steered).remove(&input);
        }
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
        let given = lock(&session.steered)
            .iter()
            .find(|(_, given)| given.message == id)
            .map(|(input, given)| (*input, given.read));
        let Some((input, read)) = given else {
            return Ok(Some(steering));
        };
        let taken = !read
            && match session.agent() {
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
            || self.check_turn(session).await.is_err()
        {
            return false;
        }
        let Some(message) = lock(&session.steered).remove(&input) else {
            return false;
        };
        let start = TurnStart {
            dequeue: Some(message.message),
            from_user: true,
            attachments: Attaching::Committed(message.attachments),
            carried: Some(input),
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

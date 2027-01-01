//! How turns flow in a chat (chat.md: "Queue", "Stopped turns", "Usage
//! limits", "Turns the agent starts itself", "Wake-ups and schedules").
//!
//! - **Queue.** A message sent while a turn runs waits in the store and goes
//!   out when the chat is idle again, one turn each, in order. A failed,
//!   stopped or waiting turn pauses it; a held (edited) message holds
//!   everything behind it.
//! - **Continue and Retry** are journaled in the same write as the turn
//!   they start, once per stopped row, so a repeat never sends twice.
//! - **Triggers.** Auto-continue after a usage limit and the agent's
//!   wake-ups are stored ([`turns`]), so they survive restarts and Moves.
//!   The trigger loop fires those that are due.

use aitvaras_contain::supervised;
use aitvaras_store::turns::{ChatTrigger, Queued};
use serde_json::Value;

use super::*;

/// What Continue sends, to the same session.
pub const CONTINUE_TEXT: &str = aitvaras_model::handed::CONTINUE;

/// Auto-continue waits this long past the reported reset, so the first
/// request after it isn't refused again.
const RESET_MARGIN_MS: u64 = 30_000;

/// Auto-continue never fires sooner than this after a stop, whatever reset it
/// knows.
const SHORTEST_WAIT_MS: u64 = 60_000;

/// How long Send now waits for the running turn to stop.
const STOP_WAIT: Duration = Duration::from_secs(30);

/// A wake-up stays the CLI's own while its process lives. If that process
/// hasn't fired it this long after it was due, it was cancelled or lost.
const NATIVE_GRACE_MS: u64 = 10 * 60 * 1000;

/// Wake-up delays, as Claude Code clamps them.
const WAKEUP_MIN_S: f64 = 60.0;
const WAKEUP_MAX_S: f64 = 3600.0;

/// How long an edit of a queued message lasts without a renewal by its
/// app. The apps renew every 20 seconds.
pub const EDIT_LEASE: Duration = Duration::from_secs(60);

/// The longest the trigger loop sleeps without looking again.
pub(super) const TRIGGER_POLL: Duration = Duration::from_secs(60);

/// A due trigger that couldn't fire yet: the trigger loop looks again at
/// `until_ms`, or as soon as the chat's status is no longer `status`.
#[derive(Clone, Copy, Debug)]
pub(super) struct TriggerWait {
    until_ms: u64,
    status: Option<ChatStatus>,
    /// A wake-up its CLI may still fire: waits only while that process
    /// runs.
    own: bool,
}

/// What firing a trigger did.
enum Fired {
    Started,
    /// Spent or pointless: it's gone.
    Done,
    /// Not now.
    Later(TriggerWait),
}

/// What Send did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    /// The message went out as a new turn.
    Started,
    /// A turn runs (or earlier messages wait): the message is queued.
    Queued(Uuid),
}

/// What a message does when a turn runs (chat.md, "A message into the
/// running turn"). Without one, it starts a turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SendTiming {
    /// The agent gets it at its next step, without stopping. One that can't
    /// gets it after the turn.
    #[default]
    IntoTurn,
    /// Waits in the queue for the turn's end.
    AfterTurn,
    /// The turn stops, and the message goes out before the queue.
    StopTurn,
}

/// How a turn shows in the transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Opening {
    /// A user bubble.
    User,
    /// A system row from Aitvaras.
    Note,
    /// A compact marker with the reason; the turn is recorded as autonomous.
    Autonomous(WakeReason),
}

/// What a turn's first write stores besides its row and running status.
/// The refusal of a delivery that already arrived.
pub(super) const ALREADY_DELIVERED: &str = "the message was already delivered";

#[derive(Clone, Debug, Default)]
pub(super) struct TurnStart {
    /// The Continue / Retry for this stopped row.
    pub(super) attempt: Option<(u64, AttemptKind)>,
    /// The queued message this turn sends.
    pub(super) dequeue: Option<Uuid>,
    /// Send it only if it's still the next to go out (the queue's own
    /// turns; Send now names its message).
    pub(super) next_only: bool,
    /// The user's own message (resumes a paused queue).
    pub(super) from_user: bool,
    /// Retry may resend this turn's text. Not for a note from Aitvaras or
    /// a compaction.
    pub(super) retryable: bool,
    /// Recheck the wake condition under the same writer as the turn start.
    pub(super) mail: Option<Uuid>,
    /// The trigger this turn fires.
    pub(super) trigger: Option<Uuid>,
    /// The message from another device's outbox this turn delivers.
    pub(super) delivery: Option<Uuid>,
    /// Only a live delivery begun after the latest Stop may resume.
    pub(super) live_at_stop_revision: Option<i64>,
    /// Not once the user stopped the chat after this revision.
    pub(super) unless_stopped: Option<i64>,
    /// Pauses (`true`) or resumes (`false`) the queue; `None` leaves it.
    pub(super) queue_paused: Option<bool>,
    /// The user's attachments that go with the message.
    pub(super) attachments: Attaching,
    /// Into the running turn, if one runs that takes it (chat.md).
    pub(super) into_turn: bool,
    /// The agent has this queued message already and starts the turn with
    /// it by itself.
    pub(super) carried: Option<InputId>,
}

/// A message's attachments: still staged, or already in the chat's
/// folder (a new chat's, moved before the chat was created).
#[derive(Clone, Debug)]
pub(super) enum Attaching {
    Staged(Vec<Uuid>),
    Committed(Vec<aitvaras_agents::AttachmentRef>),
}

impl Default for Attaching {
    fn default() -> Self {
        Attaching::Staged(Vec::new())
    }
}

impl Attaching {
    pub(super) fn is_some(&self) -> bool {
        match self {
            Attaching::Staged(ids) => !ids.is_empty(),
            Attaching::Committed(refs) => !refs.is_empty(),
        }
    }
}

impl TurnStart {
    pub(super) fn may_resume(&self, record: &ChatRecord) -> bool {
        self.from_user
            && !self.next_only
            && self.carried.is_none()
            && (self.delivery.is_none() || self.live_at_stop_revision == Some(record.stop_revision))
    }

    pub(super) fn store(
        &self,
        ctx: &mut aitvaras_store::WriteCtx<'_>,
        chat: ChatId,
        text: &str,
    ) -> Result<(), StoreError> {
        let record = chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
        if self
            .unless_stopped
            .is_some_and(|revision| record.stop_revision > revision)
        {
            return Err(StoreError::Refused("the chat was stopped"));
        }
        if record.automation_paused {
            if self.may_resume(&record) {
                turns::pause_automation(ctx, chat, false)?;
            } else if !matches!(
                self.attempt,
                Some((_, AttemptKind::Continue | AttemptKind::Retry))
            ) {
                return Err(StoreError::Refused("Chat automation paused"));
            }
        }
        if self.mail.is_some()
            && self.mail != aitvaras_store::conversation::ready(ctx.conn(), &record)?
        {
            return Err(StoreError::Refused("No pending wake-up"));
        }
        if let Some((after_seq, kind)) = self.attempt {
            turns::journal(ctx, chat, after_seq, kind)?;
        }
        if let Some(id) = self.dequeue {
            let taken = if self.next_only {
                turns::dequeue_ready(ctx, chat, id, text)?
            } else {
                turns::dequeue_unheld(ctx, chat, id)?
            };
            if !taken {
                return Err(StoreError::Refused("the message left the queue"));
            }
        }
        // Retry resends what this turn starts with, if anything.
        let attachments = match &self.attachments {
            Attaching::Committed(refs) if self.retryable => refs.as_slice(),
            _ => &[],
        };
        turns::set_last_input_with(ctx, chat, self.retryable.then_some(text), attachments)?;
        if let Some(id) = self.trigger
            && turns::take_trigger(ctx, id)?.is_none()
        {
            return Err(StoreError::Refused("the trigger already fired"));
        }
        if let Some(id) = self.delivery
            && !turns::mark_delivered(ctx, chat, id)?
        {
            return Err(StoreError::Refused(ALREADY_DELIVERED));
        }
        if let Some(paused) = self.queue_paused {
            turns::set_queue_paused(
                ctx,
                chat,
                paused || (record.automation_paused && !self.from_user),
            )?;
        }
        Ok(())
    }
}

pub(super) fn queue_is_mutable(
    ctx: &aitvaras_store::WriteCtx<'_>,
    chat: ChatId,
) -> Result<(), StoreError> {
    let chat = chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
    if chat.status == ChatStatus::Moving {
        return Err(StoreError::Refused("the chat is moving to another device"));
    }
    Ok(())
}

/// A refusal in the store's own words.
fn invalid(error: StoreError) -> ChatError {
    match error {
        StoreError::Invalid(message) => ChatError::Invalid(message),
        other => other.into(),
    }
}

impl ChatService {
    // MARK: Queue

    /// The chat's queue, in the order it goes out.
    pub async fn queue(&self, chat: ChatId) -> Result<Vec<Queued>, ChatError> {
        Ok(self
            .read(move |store| store.read(|conn| turns::queue(conn, chat)))
            .await?)
    }

    /// The user starts editing a queued message: it and everything behind
    /// it wait until [`ChatService::save_queued`] or
    /// [`ChatService::release_queued`]. The app calls this again while its
    /// editor is open, more often than every [`EDIT_LEASE`]: an edit whose
    /// app is gone ends like a cancelled one (#463).
    pub async fn hold_queued(self: &Arc<Self>, chat: ChatId, id: Uuid) -> Result<(), ChatError> {
        let _steering = self.take_back(chat, id).await?;
        self.store
            .write(move |ctx| {
                queue_is_mutable(ctx, chat)?;
                turns::set_held(ctx, chat, id, true)
            })
            .await
            .map_err(invalid)?;
        self.lease_edit(chat, id);
        Ok(())
    }

    /// How long an edit lasts without a renewal. For tests.
    pub fn set_edit_lease(&self, lease: Duration) {
        self.edit_lease_ms
            .store(lease.as_millis() as u64, Ordering::Relaxed);
    }

    /// Starts or renews the lease of an edit.
    fn lease_edit(self: &Arc<Self>, chat: ChatId, id: Uuid) {
        let lease = Duration::from_millis(self.edit_lease_ms.load(Ordering::Relaxed));
        let ends = Instant::now() + lease;
        lock(&self.edit_leases).insert((chat, id), ends);
        let service = Arc::downgrade(self);
        self.runtime.spawn(async move {
            tokio::time::sleep_until(ends).await;
            let Some(service) = service.upgrade() else {
                return;
            };
            {
                let mut leases = lock(&service.edit_leases);
                // Renewed or ended meanwhile: not this timer's edit.
                if leases.get(&(chat, id)) != Some(&ends) {
                    return;
                }
                leases.remove(&(chat, id));
            }
            // Gone from the queue: nothing to release. A moving chat's
            // queue can't change, but the Move may fail and leave the chat
            // here, so the lease goes on until then.
            if service.release_queued(chat, id).await.is_err()
                && service
                    .record(chat)
                    .await
                    .is_ok_and(|record| record.status == ChatStatus::Moving)
            {
                service.lease_edit(chat, id);
            }
        });
    }

    /// The user cancelled the edit: the message waits as it was.
    pub async fn release_queued(self: &Arc<Self>, chat: ChatId, id: Uuid) -> Result<(), ChatError> {
        self.store
            .write(move |ctx| {
                queue_is_mutable(ctx, chat)?;
                turns::set_held(ctx, chat, id, false)
            })
            .await?;
        lock(&self.edit_leases).remove(&(chat, id));
        self.kick_queue(chat);
        Ok(())
    }

    /// Saves an edited queued message and lets the queue go on.
    pub async fn save_queued(
        self: &Arc<Self>,
        chat: ChatId,
        id: Uuid,
        text: &str,
    ) -> Result<(), ChatError> {
        // The hold may have failed or run out, and the agent got it since.
        let _steering = self.take_back(chat, id).await?;
        let text = text.to_owned();
        self.store
            .write(move |ctx| {
                queue_is_mutable(ctx, chat)?;
                let queued = turns::queue(ctx.conn(), chat)?
                    .into_iter()
                    .find(|q| q.id == id);
                let text = super::validate_message(
                    &text,
                    queued
                        .as_ref()
                        .is_some_and(|message| !message.attachments.is_empty()),
                )
                .map_err(|error| StoreError::Invalid(error.to_string()))?;
                turns::edit(ctx, chat, id, &text)
            })
            .await
            .map_err(invalid)?;
        lock(&self.edit_leases).remove(&(chat, id));
        self.kick_queue(chat);
        Ok(())
    }

    /// Deletes a queued message. Not found once it went out.
    pub async fn delete_queued(self: &Arc<Self>, chat: ChatId, id: Uuid) -> Result<(), ChatError> {
        let _steering = self.take_back(chat, id).await?;
        let removed = self
            .store
            .write(move |ctx| {
                queue_is_mutable(ctx, chat)?;
                let removed = turns::queue(ctx.conn(), chat)?
                    .into_iter()
                    .find(|q| q.id == id)
                    .ok_or(StoreError::NotFound("queued message"))?;
                turns::dequeue(ctx, chat, id)?;
                Ok(removed)
            })
            .await
            .map_err(|error| match error {
                StoreError::NotFound(what) => ChatError::NotFound(what),
                other => other.into(),
            })?;
        lock(&self.edit_leases).remove(&(chat, id));
        let attachments = self.attachments().clone();
        let _ = tokio::task::spawn_blocking(move || {
            attachments.remove_committed(chat, &removed.attachments);
        })
        .await;
        self.kick_queue(chat);
        Ok(())
    }

    /// "Stop and send": the message is in the queue already, so its sender
    /// doesn't wait for the stop. If that fails, it waits there.
    pub(super) fn stop_for(self: &Arc<Self>, chat: ChatId, sent: Sent, timing: SendTiming) {
        if let (Sent::Queued(id), SendTiming::StopTurn) = (sent, timing) {
            let service = Arc::clone(self);
            self.runtime.spawn(async move {
                let _ = service.send_queued_now(chat, id).await;
            });
        }
    }

    /// Stops a running turn and sends a queued message as the next one. The
    /// rest of the queue follows once that completes.
    pub async fn send_queued_now(
        self: &Arc<Self>,
        chat: ChatId,
        id: Uuid,
    ) -> Result<(), ChatError> {
        let queued = self
            .queue(chat)
            .await?
            .into_iter()
            .find(|q| q.id == id)
            .ok_or(ChatError::NotFound("queued message"))?;
        if queued.held {
            return Err(ChatError::Invalid(
                "Finish editing the message first.".into(),
            ));
        }
        if self.record(chat).await?.status.is_active() {
            self.stop(chat).await?;
            self.wait_not_active(chat).await?;
            let read = !self.queue(chat).await?.iter().any(|q| q.id == id);
            if queued.into_turn && read {
                // The agent read it in the last moment: the stopped turn
                // has it, and goes on with it.
                let last = self
                    .read(move |store| {
                        store.read(|conn| aitvaras_store::conversation::last_turn_row(conn, chat))
                    })
                    .await?;
                return self.continue_turn(chat, last).await;
            }
        }
        let start = TurnStart {
            dequeue: Some(id),
            from_user: true,
            attachments: Attaching::Committed(queued.attachments),
            ..TurnStart::default()
        };
        self.start_turn(chat, queued.text, Opening::User, start, false)
            .await
            .map(|_| ())
    }

    async fn wait_not_active(&self, chat: ChatId) -> Result<(), ChatError> {
        let mut changes = self.store.subscribe();
        let deadline = Instant::now() + STOP_WAIT;
        loop {
            if !self.record(chat).await?.status.is_active() {
                return Ok(());
            }
            match tokio::time::timeout_at(deadline, changes.recv()).await {
                Ok(Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(_)) => return Err(StoreError::Closed.into()),
                Err(_) => return Err(ChatError::Busy),
            }
        }
    }

    /// Keeps the chat's queue from starting its next message until the
    /// hold is dropped: for a Move that waits for the running turn, which
    /// goes before the queue (devices-and-sync.md, "Move"). `None` while
    /// another hold has the chat. Not stored: a restart ends the waiting
    /// Move too.
    pub fn hold_queue(self: &Arc<Self>, chat: ChatId) -> Option<QueueHold> {
        lock(&self.queue_holds).insert(chat).then(|| QueueHold {
            service: Arc::clone(self),
            chat,
        })
    }

    /// Lets the chat's queue go on: for a chat that arrived by a Move whose
    /// queue was next on the source. Paused and held as everywhere.
    pub fn start_queue(self: &Arc<Self>, chat: ChatId) {
        self.kick_queue(chat);
    }

    /// Sends the next queued message if the chat is idle (not paused), or
    /// hands the running turn what is meant for it.
    pub(super) fn kick_queue(self: &Arc<Self>, chat: ChatId) {
        let service = Arc::clone(self);
        self.runtime.spawn(async move {
            Arc::clone(&service).drain(chat).await;
            // What waits for the running turn instead.
            let session = lock(&service.sessions).get(&chat).cloned();
            if let Some(session) = session {
                session.steer_waits.store(true, Ordering::SeqCst);
                service.hand_over(&session).await;
            }
        });
    }

    async fn drain(self: Arc<Self>, chat: ChatId) {
        // A message that left the queue meanwhile (deleted, sent now) is
        // skipped; anything else waits for the next idle moment.
        for _ in 0..4 {
            let Ok(record) = self.record(chat).await else {
                return;
            };
            if record.automation_paused || record.status != ChatStatus::Idle {
                return;
            }
            // A Move waits for this chat to be idle: it goes first, and the
            // queue moves with it. The hold's end drains again.
            if lock(&self.queue_holds).contains(&chat) {
                return;
            }
            let next = self
                .read(move |store| {
                    store.read(|conn| {
                        if turns::queue_paused(conn, chat)? {
                            return Ok(None);
                        }
                        turns::next_ready(conn, chat)
                    })
                })
                .await;
            let Ok(Some(next)) = next else {
                return;
            };
            let start = TurnStart {
                dequeue: Some(next.id),
                next_only: true,
                from_user: true,
                attachments: Attaching::Committed(next.attachments),
                ..TurnStart::default()
            };
            match self
                .start_turn(chat, next.text, Opening::User, start, false)
                .await
            {
                // It stays queued, and the user learns why.
                Err(ChatError::Store(StoreError::Refused(
                    aitvaras_store::restricted::NEEDS_LOCAL,
                ))) => {
                    self.wait_for_local(chat).await;
                    return;
                }
                Err(ChatError::Store(StoreError::Refused(_))) => {}
                _ => return,
            }
        }
    }

    // MARK: Deliveries from another device

    /// A message another device kept in its outbox while this one was
    /// offline (chat.md, "Queue"). Like [`ChatService::send`], but `id`
    /// makes it exactly once: a resend after a lost reply does nothing.
    pub async fn deliver(
        self: &Arc<Self>,
        chat: ChatId,
        id: Uuid,
        text: &str,
    ) -> Result<(), ChatError> {
        self.deliver_with(chat, id, text, Vec::new(), None, SendTiming::IntoTurn)
            .await
    }

    pub async fn deliver_with(
        self: &Arc<Self>,
        chat: ChatId,
        id: Uuid,
        text: &str,
        attachments: Vec<Uuid>,
        live_at_stop_revision: Option<i64>,
        timing: SendTiming,
    ) -> Result<(), ChatError> {
        let text = super::validate_message(text, !attachments.is_empty())?;
        if self
            .read(move |store| store.read(|conn| turns::was_delivered(conn, id)))
            .await?
        {
            return Ok(());
        }
        // The device it comes from may not know the model is gone (#282).
        self.replace_retired_model(chat).await?;
        let start = TurnStart {
            from_user: true,
            delivery: Some(id),
            live_at_stop_revision,
            attachments: Attaching::Staged(attachments),
            into_turn: timing == SendTiming::IntoTurn,
            ..TurnStart::default()
        };
        match self
            .start_turn(chat, text, Opening::User, start, true)
            .await
        {
            Ok(sent) => {
                self.stop_for(chat, sent, timing);
                Ok(())
            }
            Err(ChatError::Store(StoreError::Refused(ALREADY_DELIVERED))) => Ok(()),
            Err(error) => Err(error),
        }
    }

    // MARK: Continue and Retry

    /// Continue on a stopped row: sends exactly [`CONTINUE_TEXT`] to the
    /// same session. A repeat for the same row does nothing.
    pub async fn continue_turn(
        self: &Arc<Self>,
        chat: ChatId,
        after_seq: u64,
    ) -> Result<(), ChatError> {
        self.attempt(chat, after_seq, AttemptKind::Continue, None)
            .await
            .map(|_| ())
    }

    /// Retry on a stopped row: sends the user's last message again. A
    /// repeat for the same row does nothing.
    pub async fn retry(self: &Arc<Self>, chat: ChatId, after_seq: u64) -> Result<(), ChatError> {
        self.attempt(chat, after_seq, AttemptKind::Retry, None)
            .await
            .map(|_| ())
    }

    async fn attempted(&self, chat: ChatId, after_seq: u64) -> Result<bool, ChatError> {
        Ok(self
            .read(move |store| store.read(|conn| turns::attempt(conn, chat, after_seq)))
            .await?
            .is_some())
    }

    /// Starts the one attempt for a stopped row. False when the row had
    /// one already, so nothing was sent. `unless_stopped`: see
    /// [`TurnStart::unless_stopped`].
    pub(super) async fn attempt(
        self: &Arc<Self>,
        chat: ChatId,
        after_seq: u64,
        kind: AttemptKind,
        unless_stopped: Option<i64>,
    ) -> Result<bool, ChatError> {
        if self.attempted(chat, after_seq).await? {
            return Ok(false);
        }
        self.stopped_row(chat, after_seq).await?;
        let (text, attachments) = match kind {
            AttemptKind::Retry => self
                .read(move |store| {
                    store.read(|conn| {
                        let Some(text) = turns::last_input(conn, chat)? else {
                            return Ok(None);
                        };
                        let attachments = match turns::last_input_attachments(conn, chat)? {
                            Some(refs) => refs,
                            // Before attachments were journaled, Retry's text can
                            // be matched against the last user opening.
                            None => chats::range(conn, chat, 1, after_seq)?
                                .into_iter()
                                .rev()
                                .filter_map(|row| serde_json::from_str::<Row>(&row.json).ok())
                                .find_map(|row| match row {
                                    Row::User {
                                        text: original,
                                        attachments,
                                        ..
                                    } => Some(if original == text {
                                        attachments
                                    } else {
                                        Vec::new()
                                    }),
                                    Row::Marker(Marker::Autonomous(_)) => Some(Vec::new()),
                                    _ => None,
                                })
                                .unwrap_or_default(),
                        };
                        Ok(Some((text, attachments)))
                    })
                })
                .await?
                .ok_or_else(|| ChatError::Invalid("There's no message to retry.".into()))?,
            AttemptKind::Continue | AttemptKind::AutoContinue => {
                (CONTINUE_TEXT.to_owned(), Vec::new())
            }
        };
        let start = TurnStart {
            attempt: Some((after_seq, kind)),
            unless_stopped,
            attachments: Attaching::Committed(attachments),
            ..TurnStart::default()
        };
        match self
            .start_turn(chat, text, Opening::User, start, false)
            .await
        {
            Ok(_) => Ok(true),
            // Another click for the same row got there first.
            Err(ChatError::Busy | ChatError::Store(StoreError::Refused(_)))
                if self.attempted(chat, after_seq).await? =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    /// The row `after_seq` is the chat's last, and a turn stopped there.
    /// Returns it.
    async fn stopped_row(&self, chat: ChatId, after_seq: u64) -> Result<Row, ChatError> {
        let record = self.record(chat).await?;
        if record.status == ChatStatus::Moving {
            return Err(ChatError::Moving);
        }
        if record.status.is_active() {
            return Err(ChatError::Busy);
        }
        if after_seq == 0
            || (record.rows != after_seq
                && self
                    .read(move |store| {
                        store.read(|conn| aitvaras_store::conversation::last_turn_row(conn, chat))
                    })
                    .await?
                    != after_seq)
        {
            return Err(ChatError::NotStopped);
        }
        let row = self
            .read(move |store| store.read(|conn| chats::range(conn, chat, after_seq, after_seq)))
            .await?
            .pop()
            .ok_or(ChatError::NotStopped)?;
        let row: Row = serde_json::from_str(&row.json).map_err(StoreError::from)?;
        match &row {
            Row::Marker(Marker::Stopped(_) | Marker::StoppedWithoutAnswer | Marker::Notice(_)) => {
                Ok(row)
            }
            _ => Err(ChatError::NotStopped),
        }
    }

    // MARK: Usage limits

    pub(super) async fn turn_ended(
        self: &Arc<Self>,
        session: &Arc<Session>,
        outcome: &TurnOutcome,
        last_seq: u64,
    ) {
        let chat = session.chat;
        match outcome {
            TurnOutcome::Completed => self.kick_queue(chat),
            // Auto-continue is on by default for a usage-limit stop.
            TurnOutcome::UsageLimit { resets_at, limit } => {
                let _ = self
                    .add_auto_continue(chat, last_seq, *resets_at, limit.clone(), SHORTEST_WAIT_MS)
                    .await;
            }
            TurnOutcome::Interrupted | TurnOutcome::Failed(_) => {}
        }
    }

    /// The end of a turn at a usage limit, with the limit and its reset from
    /// the account's figures where the agent didn't say them. A reset that
    /// has passed is none.
    pub(super) async fn with_its_limit(
        &self,
        session: &Session,
        mut event: AgentEvent,
    ) -> AgentEvent {
        if let AgentEvent::TurnEnded {
            outcome: TurnOutcome::UsageLimit { resets_at, limit },
            ..
        } = &mut event
        {
            let now = self.store.now_ms() / 1000;
            *resets_at = resets_at.filter(|at| *at > now);
            if resets_at.is_none()
                && let Ok(record) = self.record(session.chat).await
            {
                let agent = session.backend.name();
                let known = self
                    .read(move |store| store.read(|conn| usage::limits(conn, &agent)))
                    .await
                    .unwrap_or_default();
                let found = match limit.as_deref() {
                    Some(name) => known.called(name, now),
                    None => known.fullest(running_model(&record), now),
                };
                if let Some(found) = found {
                    *resets_at = found.resets_at;
                    *limit = Some(found.stop_name());
                }
            }
        }
        event
    }

    async fn add_auto_continue(
        &self,
        chat: ChatId,
        after_seq: u64,
        resets_at: Option<u64>,
        limit: Option<String>,
        shortest_wait_ms: u64,
    ) -> Result<(), ChatError> {
        self.store
            .write(move |ctx| {
                // The user may have continued already.
                if turns::attempt(ctx.conn(), chat, after_seq)?.is_none() {
                    let due = due_ms(resets_at, ctx.now_ms(), shortest_wait_ms);
                    turns::add_trigger(ctx, chat, &TriggerKind::AutoContinue { after_seq }, due)?;
                    turns::plan_auto_continue(ctx, chat, due, limit.as_deref())?;
                    // The figures may have changed since the turn ended.
                    if let Some(record) = chats::get(ctx.conn(), chat)? {
                        replan(ctx, record.running_agent())?;
                    }
                }
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Turns "Auto-continue when the limit resets" on or off for the chat's
    /// usage-limit stop. On authorizes exactly one continuation.
    pub async fn set_auto_continue(&self, chat: ChatId, on: bool) -> Result<(), ChatError> {
        if !on {
            self.store
                .write(move |ctx| turns::cancel_auto_continue(ctx, chat))
                .await?;
            return Ok(());
        }
        let after_seq = self
            .read(move |store| {
                store.read(|conn| aitvaras_store::conversation::last_turn_row(conn, chat))
            })
            .await?;
        let Row::Marker(Marker::Stopped(TurnOutcome::UsageLimit { resets_at, limit })) =
            self.stopped_row(chat, after_seq).await?
        else {
            return Err(ChatError::NotStopped);
        };
        if self.attempted(chat, after_seq).await? {
            return Err(ChatError::NotStopped);
        }
        // The user asks for it now: a reset since the stop is no reason to wait.
        self.add_auto_continue(chat, after_seq, resets_at, limit, 0)
            .await
    }

    /// "Keep this Mac awake until it continues": held while the chat's
    /// auto-continue waits, released when it starts or is cancelled. The
    /// app holds the power assertion while any chat asks for it.
    pub async fn set_keep_awake(&self, chat: ChatId, on: bool) -> Result<(), ChatError> {
        self.store
            .write(move |ctx| turns::set_keep_awake(ctx, chat, on))
            .await
            .map_err(|error| match error {
                StoreError::Refused(_) => ChatError::Invalid(
                    "Keep awake needs a continuation to wait for: turn on auto-continue first."
                        .into(),
                ),
                other => other.into(),
            })
    }

    /// "Continue with…": the chat switches to `kind` from now on, exactly
    /// like a switch in the Model chip, and continues; the Continue carries
    /// the catch-up (#282). Nothing switches back.
    pub async fn continue_with(
        self: &Arc<Self>,
        chat: ChatId,
        after_seq: u64,
        backend: impl Into<Backend> + Send,
    ) -> Result<(), ChatError> {
        let backend = backend.into();
        if self.attempted(chat, after_seq).await? {
            return Ok(());
        }
        let record = self.record(chat).await?;
        if parse_backend(&record.agent)? != backend {
            self.stopped_row(chat, after_seq).await?;
            self.switch_for_continue(chat, backend).await?;
        }
        self.attempt(chat, after_seq, AttemptKind::Continue, None)
            .await
            .map(|_| ())
    }

    // MARK: Wake-ups and triggers

    /// The CLI accepted a wake-up: it's stored, so it fires even after a
    /// restart or a Move ends the CLI that would have fired it.
    pub(super) async fn record_wakeup(&self, session: &Session, input: &Value) {
        let chat = session.chat;
        let Some(delay) = input["delaySeconds"].as_f64().filter(|d| d.is_finite()) else {
            return;
        };
        let prompt = input["prompt"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned();
        if prompt.is_empty() || prompt.len() > MAX_MESSAGE_BYTES {
            return;
        }
        let due = self.store.now_ms() + (delay.clamp(WAKEUP_MIN_S, WAKEUP_MAX_S) * 1000.0) as u64;
        let stored = self
            .store
            .write(move |ctx| {
                turns::add_trigger(ctx, chat, &TriggerKind::Wakeup { prompt }, Some(due))
            })
            .await;
        if let Ok(id) = stored {
            lock(&session.own_wakeups).insert(id);
        }
    }

    /// The CLI fired a wake-up itself: its stored copy is spent.
    /// Only one this process set counts: an older one is the core's.
    /// `own_turn`: it isn't inside the user's running turn, so Retry
    /// resends its prompt; otherwise that turn keeps its Retry.
    pub(super) async fn native_trigger_fired(
        &self,
        session: &Session,
        reason: WakeReason,
        own_turn: bool,
    ) {
        if reason != WakeReason::Wakeup {
            return;
        }
        let chat = session.chat;
        let own = lock(&session.own_wakeups).clone();
        let taken = self
            .store
            .write(move |ctx| {
                let first = turns::chat_triggers(ctx.conn(), chat)?
                    .into_iter()
                    .find(|t| matches!(t.kind, TriggerKind::Wakeup { .. }) && own.contains(&t.id));
                if let Some(first) = &first {
                    turns::take_trigger(ctx, first.id)?;
                    // Retry resends its prompt, as for one the core fires.
                    if let TriggerKind::Wakeup { prompt } = &first.kind
                        && own_turn
                    {
                        turns::set_last_input(ctx, chat, Some(prompt))?;
                    }
                }
                Ok(first.map(|t| t.id))
            })
            .await;
        if let Ok(Some(id)) = taken {
            lock(&session.own_wakeups).remove(&id);
        }
    }

    /// Clears the chat's wake-ups and auto-continue (archiving it).
    pub async fn clear_triggers(&self, chat: ChatId) -> Result<(), ChatError> {
        self.store
            .write(move |ctx| turns::clear_triggers(ctx, chat))
            .await?;
        Ok(())
    }

    /// Fires every trigger that is due. Returns how many started a turn.
    pub async fn fire_due_triggers(self: &Arc<Self>) -> usize {
        let now = self.store.now_ms();
        let Ok(due) = self
            .read(move |store| store.read(|conn| turns::due(conn, now)))
            .await
        else {
            return 0;
        };
        let mut started = 0;
        for trigger in due {
            let id = trigger.id;
            if self.waits(&trigger, now).await {
                continue;
            }
            match self.fire(trigger, now).await {
                Fired::Started => {
                    started += 1;
                    lock(&self.trigger_waits).remove(&id);
                }
                Fired::Done => {
                    lock(&self.trigger_waits).remove(&id);
                }
                Fired::Later(wait) => {
                    lock(&self.trigger_waits).insert(id, wait);
                }
            }
        }
        self.retry_local_waits().await;
        started + self.wake_conversations().await
    }

    /// The trigger couldn't fire a moment ago, and nothing changed since.
    async fn waits(&self, trigger: &ChatTrigger, now: u64) -> bool {
        let Some(wait) = lock(&self.trigger_waits).get(&trigger.id).copied() else {
            return false;
        };
        if now >= wait.until_ms {
            return false;
        }
        if wait.own && !self.owns_wakeup(trigger.chat, trigger.id) {
            return false;
        }
        match wait.status {
            None => true,
            Some(status) => self
                .record(trigger.chat)
                .await
                .is_ok_and(|record| record.status == status),
        }
    }

    /// When the trigger loop looks again: the next trigger due, or the end
    /// of a due one's wait. A change to the chats wakes it sooner.
    pub async fn next_trigger_ms(&self) -> Option<u64> {
        let all = self
            .read(|store| store.read(turns::all_triggers))
            .await
            .ok()?;
        let mut waits = lock(&self.trigger_waits);
        waits.retain(|id, _| all.iter().any(|t| t.id == *id));
        all.iter()
            .filter_map(|t| {
                let due = t.due_ms?;
                Some(waits.get(&t.id).map_or(due, |w| due.max(w.until_ms)))
            })
            .min()
    }

    async fn fire(self: &Arc<Self>, trigger: ChatTrigger, now: u64) -> Fired {
        let chat = trigger.chat;
        let result: Result<bool, ChatError> = match &trigger.kind {
            TriggerKind::AutoContinue { after_seq } => {
                if self.attempted(chat, *after_seq).await.unwrap_or(false) {
                    self.drop_trigger(trigger.id).await;
                    return Fired::Done;
                }
                // Journaling the attempt spends the trigger in the same
                // write, so it fires exactly once.
                self.attempt(chat, *after_seq, AttemptKind::AutoContinue, None)
                    .await
            }
            TriggerKind::Wakeup { prompt } => {
                // Only the process that set it fires it itself, until the
                // grace ends: then it never will, and the core does.
                let session = lock(&self.sessions).get(&chat).cloned();
                if self.owns_wakeup(chat, trigger.id) {
                    let grace_ends = trigger
                        .due_ms
                        .unwrap_or(now)
                        .saturating_add(NATIVE_GRACE_MS + 1);
                    if now < grace_ends {
                        return Fired::Later(TriggerWait {
                            until_ms: grace_ends,
                            status: None,
                            own: true,
                        });
                    }
                    if let Some(session) = &session {
                        lock(&session.own_wakeups).remove(&trigger.id);
                    }
                }
                let start = TurnStart {
                    trigger: Some(trigger.id),
                    ..TurnStart::default()
                };
                self.start_turn(
                    chat,
                    prompt.clone(),
                    Opening::Autonomous(WakeReason::Wakeup),
                    start,
                    false,
                )
                .await
                .map(|_| true)
            }
        };
        match result {
            Ok(true) => Fired::Started,
            Ok(false) => Fired::Done,
            // The chat moved on, or is gone: nothing left to fire.
            Err(ChatError::NotStopped | ChatError::NotFound(_)) => {
                self.drop_trigger(trigger.id).await;
                Fired::Done
            }
            // Busy, moving, or runs elsewhere: it fires once the chat
            // changes, or tries again in a minute.
            Err(_) => Fired::Later(TriggerWait {
                until_ms: now.saturating_add(TRIGGER_POLL.as_millis() as u64),
                status: self.record(chat).await.ok().map(|record| record.status),
                own: false,
            }),
        }
    }

    /// The chat's running CLI process set this wake-up, so it fires it.
    fn owns_wakeup(&self, chat: ChatId, trigger: Uuid) -> bool {
        lock(&self.sessions).get(&chat).is_some_and(|session| {
            session.agent().is_some() && lock(&session.own_wakeups).contains(&trigger)
        })
    }

    async fn drop_trigger(&self, id: Uuid) {
        let _ = self
            .store
            .write(move |ctx| turns::take_trigger(ctx, id).map(|_| ()))
            .await;
    }

    /// Runs the trigger loop until the service is dropped: fires what is
    /// due, then sleeps until the next trigger (at most a minute) or a
    /// change to the chats.
    pub fn start_triggers(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.runtime.spawn(supervised(move || {
            let weak = weak.clone();
            async move {
                let Some(mut changes) = weak.upgrade().map(|service| service.store.subscribe())
                else {
                    return;
                };
                loop {
                    let wait = {
                        let Some(service) = weak.upgrade() else {
                            return;
                        };
                        service.end_full_access_sweep().await;
                        service.pass_on_overdue().await;
                        service.fire_due_triggers().await;
                        let next = [
                            service.next_trigger_ms().await,
                            service.next_full_access_end().await,
                            service.next_overdue().await,
                        ]
                        .into_iter()
                        .flatten()
                        .min();
                        let now = service.store.now_ms();
                        next.map_or(TRIGGER_POLL, |due| {
                            Duration::from_millis(due.saturating_sub(now)).min(TRIGGER_POLL)
                        })
                        .max(Duration::from_millis(250))
                    };
                    let deadline = Instant::now() + wait;
                    loop {
                        tokio::select! {
                            () = tokio::time::sleep_until(deadline) => break,
                            change = changes.recv() => match change {
                                Ok(Change::Chats) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break,
                                Ok(_) => {}
                                Err(_) => return,
                            },
                        }
                    }
                }
            }
        }));
    }
}

/// The chat's queue is held back for a Move ([`ChatService::hold_queue`]).
/// Dropping it lets the queue go on: when the Move didn't happen, its next
/// message starts then.
pub struct QueueHold {
    service: Arc<ChatService>,
    chat: ChatId,
}

impl std::fmt::Debug for QueueHold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueueHold")
            .field("chat", &self.chat)
            .finish_non_exhaustive()
    }
}

impl Drop for QueueHold {
    fn drop(&mut self) {
        lock(&self.service.queue_holds).remove(&self.chat);
        self.service.kick_queue(self.chat);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use aitvaras_model::{ChatId, ProjectId};
    use aitvaras_store::chats::{self, NewChat};
    use aitvaras_store::turns::AttemptKind;
    use aitvaras_store::{Store, StoreConfig, StoreError};
    use aitvaras_testkit::{ManualClock, SequentialIds};

    use super::{ALREADY_DELIVERED, TurnStart};

    fn store() -> (tempfile::TempDir, Store, ChatId) {
        let dir = tempfile::tempdir().unwrap();
        let ids = SequentialIds::new();
        let store = Store::open(StoreConfig {
            path: dir.path().join("core.sqlite"),
            clock: ManualClock::new(),
            ids: ids.clone(),
            readers: 1,
        })
        .unwrap();
        let chat = ChatId::new(ids.as_ref());
        store
            .write_blocking(move |ctx| {
                chats::create(
                    ctx,
                    &NewChat {
                        id: chat,
                        project: ProjectId::GENERAL,
                        agent: "claude".into(),
                        title: "Hello".into(),
                        mode: None,
                        user_started: true,
                        model: String::new(),
                        effort: String::new(),
                    },
                )
            })
            .unwrap();
        (dir, store, chat)
    }

    fn start(store: &Store, chat: ChatId, start: TurnStart) -> Result<(), StoreError> {
        store.write_blocking(move |ctx| start.store(ctx, chat, "hello"))
    }

    #[test]
    fn worker_first_turn_preserves_a_brief_edited_before_dequeue() {
        use aitvaras_store::{turns, workers};
        let (_dir, store, chat) = store();
        let id = store
            .write_blocking(move |ctx| {
                let creator = ChatId::new(ctx.ids());
                workers::record_start(ctx, creator, chat, "hello", None, None)
            })
            .unwrap();
        let first = TurnStart {
            dequeue: Some(id),
            next_only: true,
            from_user: true,
            ..Default::default()
        };
        // While repository preparation is running the user saves an edit under the same ID.
        store
            .write_blocking(move |ctx| {
                turns::set_held(ctx, chat, id, true)?;
                turns::edit(ctx, chat, id, "Edited brief")
            })
            .unwrap();
        assert!(matches!(
            start(&store, chat, first.clone()),
            Err(StoreError::Refused(_))
        ));
        let next = store.read(|c| turns::next_ready(c, chat)).unwrap().unwrap();
        assert_eq!(next.text, "Edited brief");
        store
            .write_blocking(move |ctx| first.store(ctx, chat, &next.text))
            .unwrap();
        assert!(store.read(|c| turns::queue(c, chat)).unwrap().is_empty());
    }

    /// The CLI goes on with a message by itself, wherever it is in the queue.
    /// A Stop or an edit just before the write stays in force.
    #[test]
    fn a_carried_message_resumes_nothing_and_needs_no_place() {
        use aitvaras_store::turns;
        let (_dir, store, chat) = store();
        let ids = store
            .write_blocking(move |ctx| {
                let first = turns::enqueue_as(ctx, chat, "hello", &[], true)?;
                turns::set_held(ctx, chat, first, true)?;
                Ok([first, turns::enqueue_as(ctx, chat, "hello", &[], true)?])
            })
            .unwrap();
        let carried = |id| TurnStart {
            dequeue: Some(id),
            from_user: true,
            carried: Some(aitvaras_agents::InputId(id)),
            ..Default::default()
        };
        let refused = |result| matches!(result, Err(StoreError::Refused(_)));
        assert!(refused(start(&store, chat, carried(ids[0]))), "held");
        store
            .write_blocking(move |ctx| turns::pause_automation(ctx, chat, true))
            .unwrap();
        assert!(refused(start(&store, chat, carried(ids[1]))), "paused");
        store
            .write_blocking(move |ctx| turns::pause_automation(ctx, chat, false))
            .unwrap();
        start(&store, chat, carried(ids[1])).unwrap();
    }

    /// Review of #216: two deliveries of the same message that both passed
    /// the read check (a resend racing the first). The second write is
    /// refused.
    #[test]
    fn a_racing_second_delivery_is_refused_in_the_write() {
        let (_dir, store, chat) = store();
        let delivery = TurnStart {
            delivery: Some(uuid::Uuid::from_u128(7)),
            ..TurnStart::default()
        };
        start(&store, chat, delivery.clone()).unwrap();
        assert!(matches!(
            start(&store, chat, delivery),
            Err(StoreError::Refused(ALREADY_DELIVERED))
        ));
    }

    /// Two clicks on Continue that both passed the read check: the second
    /// write is refused.
    #[test]
    fn a_racing_second_attempt_is_refused_in_the_write() {
        let (_dir, store, chat) = store();
        let attempt = |kind| TurnStart {
            attempt: Some((4, kind)),
            ..TurnStart::default()
        };
        start(&store, chat, attempt(AttemptKind::Continue)).unwrap();
        assert!(matches!(
            start(&store, chat, attempt(AttemptKind::Retry)),
            Err(StoreError::Refused(_))
        ));
    }
}

/// The model the chat's last turn ran with. `None`: the CLI's own default.
fn running_model(record: &ChatRecord) -> Option<&str> {
    let switched = !record.ran.is_empty() && record.ran != record.agent;
    let model = if switched {
        &record.ran_model
    } else {
        &record.model
    };
    (!model.is_empty()).then_some(model.as_str())
}

/// When a chat goes on after a limit that resets at `resets_at` (Unix
/// seconds).
fn due_ms(resets_at: Option<u64>, now_ms: u64, shortest_wait_ms: u64) -> Option<u64> {
    let due = resets_at?
        .saturating_mul(1000)
        .saturating_add(RESET_MARGIN_MS);
    Some(due.max(now_ms.saturating_add(shortest_wait_ms)))
}

/// The plans of every chat that waits for a limit of `agent`, by its newest
/// figures: another limit may be the one that is used up, or its reset moved.
pub(super) fn replan(
    ctx: &mut aitvaras_store::WriteCtx<'_>,
    agent: &str,
) -> Result<(), StoreError> {
    let limits = usage::limits(ctx.conn(), agent)?;
    let now_ms = ctx.now_ms();
    for trigger in turns::all_triggers(ctx.conn())? {
        // One that is due already goes on now.
        if !matches!(trigger.kind, TriggerKind::AutoContinue { .. })
            || trigger.due_ms.is_some_and(|due| due <= now_ms)
        {
            continue;
        }
        let Some(record) = chats::get(ctx.conn(), trigger.chat)? else {
            continue;
        };
        if record.running_agent() != agent {
            continue;
        }
        let limit = limits.replanned(
            trigger.limit.as_deref(),
            trigger.due_ms.is_some(),
            running_model(&record),
            now_ms / 1000,
        );
        if let Some(limit) = limit
            && limit.resets_at.is_some()
        {
            let due = due_ms(limit.resets_at, now_ms, SHORTEST_WAIT_MS);
            turns::plan_auto_continue(ctx, trigger.chat, due, Some(&limit.stop_name()))?;
        }
    }
    Ok(())
}

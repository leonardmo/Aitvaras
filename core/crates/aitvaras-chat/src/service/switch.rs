//! Switching the agent in a running chat (#282, chat.md "Switching the
//! agent"). The user picks another agent at any time; the chat's next turn
//! switches. That turn carries a catch-up handover of what the new backend
//! hasn't seen. Over its budget, the message waits at the head of the
//! queue and a card asks how to send it.

use std::collections::BTreeSet;
use std::sync::Arc;

use aitvaras_agents::transcript::{Marker, Row};
use aitvaras_agents::{AttachmentRef, InputId, TurnOutcome};
use aitvaras_model::ChatId;
use aitvaras_store::chats::{self, ChatRecord, ChatStatus};
use aitvaras_store::{StoreError, backends, turns};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::flow::{Opening, TurnStart};
use super::{
    ChatError, ChatService, Session, StartOptions, blocking, lock, parse_agent, parse_backend,
};
use crate::bridge::{Backend, agent_title, backend_title};
use crate::handover::{self, Choice, How, Missed, TRANSCRIPT_FILE};
use crate::launcher::LaunchMode;

/// The held message's card, as stored with it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Wait {
    /// The queued message that waits.
    pub queued: Option<Uuid>,
    pub choice: Option<Choice>,
    /// The old agent writes the summary; it started at this row count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summarizing_from: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Why the last summary didn't arrive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

impl Wait {
    /// The old agent writes the summary now. Its turn can also end without
    /// a turn-end event (its CLI didn't start, Stop before it attached, a
    /// restart): the chat is then Failed or Stopped, and nothing is.
    pub(super) fn summarizing(&self, status: ChatStatus) -> bool {
        self.summarizing_from.is_some()
            && self.summary.is_none()
            && self.failed.is_none()
            && !self.summary_lost(status)
    }

    /// A summary turn ended without its summary or its reason.
    fn summary_lost(&self, status: ChatStatus) -> bool {
        self.summarizing_from.is_some()
            && self.summary.is_none()
            && self.failed.is_none()
            && matches!(status, ChatStatus::Failed | ChatStatus::Stopped)
    }
    /// A lost summary as what it is: a failed one, with its reason.
    fn settled(mut self, status: ChatStatus) -> Self {
        if self.summary_lost(status) {
            self.summarizing_from = None;
            self.failed = Some(SUMMARY_LOST.into());
        }
        self
    }

    pub(super) fn read(conn: &Connection, chat: ChatId) -> Result<Option<Self>, StoreError> {
        Ok(backends::wait(conn, chat)?.map(|json| serde_json::from_str(&json).unwrap_or_default()))
    }

    fn json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }
}

/// Stores a lost summary as failed, in the same write that takes the chat
/// out of Failed or Stopped (Resume): after it, nothing tells it from a
/// running one.
pub(super) fn settle(
    ctx: &mut aitvaras_store::WriteCtx<'_>,
    chat: ChatId,
    status: ChatStatus,
) -> Result<(), StoreError> {
    let Some(wait) = Wait::read(ctx.conn(), chat)? else {
        return Ok(());
    };
    let settled = wait.clone().settled(status);
    if settled != wait {
        backends::set_wait(ctx, chat, &settled.json())?;
    }
    Ok(())
}

/// Why a summary turn that ended on its own didn't bring one.
const SUMMARY_LOST: &str = "its turn ended before it wrote one.";

/// The user's answer to the over-budget card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandoverAnswer {
    Send(Choice),
    /// The message goes back into the editor.
    Cancel,
}

/// A message the user took back from the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Returned {
    pub text: String,
    /// Staged again, so the composer can send them with the next message.
    pub attachments: Vec<AttachmentRef>,
}

/// What a pending switch will carry, for the composer's line and the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoverState {
    pub from: Backend,
    pub to: Backend,
    /// Messages the new backend hasn't seen.
    pub messages: u64,
    /// Estimated tokens of the full handover.
    pub tokens: u64,
    pub budget: u64,
    pub over_budget: bool,
    /// "Send everything" fits a known window.
    pub everything: bool,
    /// The card, while a message waits for the user's answer.
    pub card: Option<HandoverCard>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoverCard {
    /// The queued message that waits.
    pub queued: Option<Uuid>,
    /// Why the old agent can't summarize, when it can't.
    pub summarize_blocked: Option<String>,
    /// The old agent writes the summary now.
    pub summarizing: bool,
    /// Why the last summary didn't arrive.
    pub failed: Option<String>,
}

/// A backend other than the current one with a session in the chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendSession {
    pub backend: Backend,
    /// Messages since it last ran.
    pub new_messages: u64,
}

/// What a turn start does about a pending switch.
pub(super) enum Gate {
    /// No switch is pending, or the turn runs on the current backend.
    Stay,
    /// The switch applied: the turn runs on this session, whose Send lock
    /// this holds.
    Switched(Arc<Session>, tokio::sync::OwnedMutexGuard<()>),
    /// The user picked the old agent again while this applied: nothing
    /// switched, so the Send starts over on what the chat runs on now.
    Retry,
    /// Over budget: the message waits in the queue for the card.
    Held(Uuid),
}

/// What a backend missed and how big it is.
struct Prepared {
    /// What the two agents are called, with the account's name if it has
    /// one: two accounts of one agent read alike otherwise.
    from: String,
    to: String,
    seen: u64,
    missed: Missed,
    /// Files edited anywhere in the chat, for a shortened handover.
    files: BTreeSet<String>,
    window: Option<u64>,
    wait: Option<Wait>,
}

/// Reads rows `first..=last`, skipping ones this version can't read.
fn rows(conn: &Connection, chat: ChatId, first: u64, last: u64) -> Result<Vec<Row>, StoreError> {
    if first > last {
        return Ok(Vec::new());
    }
    Ok(chats::range(conn, chat, first, last)?
        .into_iter()
        .filter_map(|row| serde_json::from_str::<Row>(&row.json).ok())
        .collect())
}

/// What the new backend missed: the rows after its watermark, by
/// sequence, so rows this version can't read shift nothing. `files`: also
/// every file the chat touched, for a shortened handover, which reads the
/// whole chat.
fn prepare(conn: &Connection, record: &ChatRecord, files: bool) -> Result<Prepared, StoreError> {
    let title = |name: &str| match Backend::parse(name) {
        Some(backend) => backend_title(conn, &backend),
        None => Ok(name.to_owned()),
    };
    let seen = backends::parked_one(conn, record.id, &record.agent)?
        .map_or(0, |parked| parked.seen)
        .min(record.rows);
    let missed = Missed::read(&rows(conn, record.id, seen + 1, record.rows)?);
    let files = if files {
        Missed::read(&rows(conn, record.id, 1, record.rows)?).files
    } else {
        BTreeSet::new()
    };
    Ok(Prepared {
        from: title(&record.ran)?,
        to: title(&record.agent)?,
        seen,
        missed,
        files,
        window: backends::window(conn, &record.agent, &record.model)?,
        wait: Wait::read(conn, record.id)?,
    })
}

/// Why the agent the chat runs on can't write a summary: its last turn
/// stopped at its usage limit.
fn summarize_blocked(conn: &Connection, record: &ChatRecord) -> Result<Option<String>, StoreError> {
    let from = parse_agent(&record.ran)
        .map(agent_title)
        .unwrap_or("The old agent");
    let first = record.rows.saturating_sub(50).max(1);
    for row in rows(conn, record.id, first, record.rows)?.iter().rev() {
        match row {
            Row::Marker(Marker::Stopped(TurnOutcome::UsageLimit { .. })) => {
                return Ok(Some(format!("{from} is at its usage limit")));
            }
            Row::User { .. } | Row::Assistant { .. } => break,
            _ => {}
        }
    }
    Ok(None)
}

/// The pending switch's handover state, for the transcript screen. `None`
/// without a pending switch, or for an agent this version doesn't know.
pub fn handover_state(
    conn: &Connection,
    record: &ChatRecord,
) -> Result<Option<HandoverState>, StoreError> {
    if !record.switch_pending() {
        return Ok(None);
    }
    let (Some(from), Some(to)) = (Backend::parse(&record.ran), Backend::parse(&record.agent))
    else {
        return Ok(None);
    };
    let prepared = prepare(conn, record, false)?;
    let header = handover::header(
        &prepared.from,
        &prepared.to,
        prepared.missed.messages(),
        TRANSCRIPT_FILE,
    );
    let tokens = if prepared.missed.is_empty() {
        0
    } else {
        handover::tokens(&handover::full(&header, &prepared.missed))
    };
    let budget = handover::budget(prepared.window);
    let card = match prepared
        .wait
        .clone()
        .map(|wait| wait.settled(record.status))
    {
        Some(wait) => Some(HandoverCard {
            queued: wait.queued,
            summarize_blocked: summarize_blocked(conn, record)?,
            summarizing: wait.summarizing(record.status),
            failed: wait.failed,
        }),
        None => None,
    };
    Ok(Some(HandoverState {
        from,
        to,
        messages: prepared.missed.messages() as u64,
        tokens,
        budget,
        over_budget: tokens > budget,
        everything: handover::fits_everything(tokens, prepared.window),
        card,
    }))
}

/// The chat's other backends that kept a session, and how many messages
/// each would catch up on.
pub fn backend_sessions(
    conn: &Connection,
    record: &ChatRecord,
) -> Result<Vec<BackendSession>, StoreError> {
    let parked = backends::parked(conn, record.id)?;
    if parked.iter().all(|p| p.session.is_none()) {
        return Ok(Vec::new());
    }
    let mut sessions = Vec::new();
    for parked in parked {
        if parked.session.is_none() || parked.backend == record.running_agent() {
            continue;
        }
        let Some(backend) = Backend::parse(&parked.backend) else {
            continue;
        };
        // Only what it missed: this runs on every change to the chat.
        let missed = rows(conn, record.id, parked.seen + 1, record.rows)?;
        sessions.push(BackendSession {
            backend,
            new_messages: Missed::read(&missed).messages() as u64,
        });
    }
    Ok(sessions)
}

/// The queue was paused for the summary, not by the user: what waits behind
/// the card's message goes on. After a Stop it stays as the user left it.
fn end_summary_pause(
    ctx: &mut aitvaras_store::WriteCtx<'_>,
    chat: ChatId,
) -> Result<(), StoreError> {
    if !chats::get(ctx.conn(), chat)?.is_some_and(|r| r.automation_paused) {
        turns::set_queue_paused(ctx, chat, false)?;
    }
    Ok(())
}

/// Writes the card back as `next`, if it is still as `seen`. Picking an
/// agent may have released it since it was read, and a card with no switch
/// pending could never be answered (#489).
fn replace_wait(
    ctx: &mut aitvaras_store::WriteCtx<'_>,
    chat: ChatId,
    seen: &Wait,
    next: &Wait,
) -> Result<bool, StoreError> {
    if Wait::read(ctx.conn(), chat)?.as_ref() != Some(seen) {
        return Ok(false);
    }
    backends::set_wait(ctx, chat, &next.json())?;
    Ok(true)
}

/// A card was released by going back to the agent the chat runs on. Its
/// message is the user's and is sent as it is, so their Stop and a paused
/// queue end for it. A card whose message is gone lifts nothing.
fn resume_for_held(
    ctx: &mut aitvaras_store::WriteCtx<'_>,
    chat: ChatId,
    wait: &str,
) -> Result<(), StoreError> {
    let wait: Wait = serde_json::from_str(wait).unwrap_or_default();
    let waits = match wait.queued {
        Some(id) => turns::queue(ctx.conn(), chat)?
            .iter()
            .any(|item| item.id == id),
        None => false,
    };
    if waits {
        turns::pause_automation(ctx, chat, false)?;
    } else if wait.choice == Some(Choice::Summarize) {
        end_summary_pause(ctx, chat)?;
    }
    Ok(())
}

/// The question the old agent answers for "Summarize".
fn summary_prompt(from: &str, to: &str) -> String {
    format!(
        "[Aitvaras] The user is switching this chat from {from} to {to}, which starts without \
         your context. Answer with a structured handover for it: the task, what's done, \
         what's open, decisions made and why, and every file touched. Don't start new work."
    )
}

impl ChatService {
    /// Switches the chat to `kind` with `model` and `effort` from its next
    /// turn (#282). The same agent only changes the model. While the chat
    /// is idle, the old agent stops at once, so wake-ups it set are the
    /// core's to fire on the new one.
    pub async fn set_agent(
        self: &Arc<Self>,
        chat: ChatId,
        backend: impl Into<Backend> + Send,
        model: &str,
        effort: &str,
    ) -> Result<(), ChatError> {
        let backend = backend.into();
        let record = self.record(chat).await?;
        if record.status == ChatStatus::Moving {
            return Err(ChatError::Moving);
        }
        if parse_backend(&record.agent)? == backend {
            return self.set_model(chat, model, effort).await;
        }
        self.check_account(&backend).await?;
        let (model, effort) = self.pin(&backend, model, effort).await?;
        self.check_restricted(chat, &backend, &model).await?;
        let kind = self.kind_of(&backend, &model).await;
        let name = backend.name();
        // Serialized with the card's answers and with turn starts: an
        // answer stored after the release would leave a card with no
        // switch pending (#441).
        let (session, sending) = self.locked_session(chat).await?;
        let turn_open = session.state.lock().await.edit_turn.is_some();
        // Picking between Pi and another agent ends Full access
        // (`backends::pick`): an idle agent outside the sandbox ends first.
        let now = self.record(chat).await?;
        if !now.sandboxed() && !now.status.is_active() {
            let _launching = session.launching.lock().await;
            self.detach(&session).await;
        }
        let cancelled = self
            .store
            .write(move |ctx| {
                backends::pick(ctx, chat, &name, &model, &effort)?;
                chats::follow(ctx, chat, &kind, true)?;
                // Back to the agent it runs on: no switch, so no card. A
                // message held for one goes as it is.
                let before = chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
                if before.switch_pending() {
                    return Ok(false);
                }
                let Some(wait) = backends::release(ctx, chat)? else {
                    return Ok(false);
                };
                // The held message is the user's: it goes, also after a
                // Stop, a failed turn or a summary that paused the queue.
                resume_for_held(ctx, chat, &wait)?;
                if turn_open {
                    // That agent's turn is open at the card (one it started
                    // itself, or the summary): the status is the turn's own
                    // (its question may wait for the user), and the message
                    // goes when it has ended, never into it.
                    if before.status == ChatStatus::NeedsYou {
                        chats::set_status(ctx, chat, ChatStatus::NeedsYou, None)?;
                    }
                    return Ok(false);
                }
                if matches!(before.status, ChatStatus::Stopped | ChatStatus::Failed) {
                    chats::set_status(ctx, chat, ChatStatus::Idle, None)?;
                }
                Ok(true)
            })
            .await?;
        self.follow_children(chat).await;
        drop(sending);
        if cancelled {
            self.kick_queue(chat);
        } else if !record.status.is_active() {
            self.park_idle(chat).await;
        }
        Ok(())
    }

    /// The chat's session with its `sending` lock held: what changes the
    /// chat between its turns runs under it, one at a time and never beside
    /// a turn start. A switch or the cleanup of a broken turn can replace
    /// the session while this waits: then again, on the one that replaced
    /// it. On the old one, nothing would reach the agent that runs now.
    pub(super) async fn locked_session(
        &self,
        chat: ChatId,
    ) -> Result<(Arc<Session>, tokio::sync::OwnedMutexGuard<()>), ChatError> {
        loop {
            let record = self.record(chat).await?;
            let session = self.session(&record, parse_agent(record.running_agent())?);
            let sending = Arc::clone(&session.sending).lock_owned().await;
            if self.is_current(&session) {
                return Ok((session, sending));
            }
        }
    }

    /// Ends the old agent's process of an idle chat whose switch waits.
    pub(super) async fn park_idle(&self, chat: ChatId) {
        let Some(session) = lock(&self.sessions).get(&chat).cloned() else {
            return;
        };
        let Ok(record) = self.record(chat).await else {
            return;
        };
        if !record.switch_pending() || record.status.is_active() {
            return;
        }
        let _launching = session.launching.lock().await;
        // A turn may have started on it meanwhile (a native wake-up).
        match self.record(chat).await {
            Ok(record) if record.switch_pending() && !record.status.is_active() => {}
            _ => return,
        }
        self.detach(&session).await;
        // A Full access that was chosen for it ends with it, as when the
        // user picks another agent between turns.
        let ended = self
            .store
            .write(move |ctx| backends::end_left_full_access(ctx, chat))
            .await;
        if ended.is_ok() {
            self.follow_children(chat).await;
        }
    }

    /// Before a turn starts: applies a pending switch, or holds the
    /// message when its handover is over budget and nobody chose yet.
    /// Notes (a summary for the new agent, a Move's preparation) and
    /// compactions run on the current backend.
    pub(super) async fn switch_gate(
        self: &Arc<Self>,
        record: &ChatRecord,
        text: &str,
        opening: Opening,
        start: &TurnStart,
        attachments: &[AttachmentRef],
        old: &Arc<Session>,
    ) -> Result<Gate, ChatError> {
        if !record.switch_pending() || opening == Opening::Note || text == super::COMPACT_COMMAND {
            return Ok(Gate::Stay);
        }
        let chat = record.id;
        parse_agent(&record.ran)?;
        parse_agent(&record.agent)?;
        let rec = record.clone();
        let prepared = self
            .read(move |store| store.read(|conn| prepare(conn, &rec, true)))
            .await?;
        let file =
            crate::attachments::chat_dir(self.attachments().root(), chat).join(TRANSCRIPT_FILE);
        let file_text = file.display().to_string();
        let missed = &prepared.missed;
        let choice = prepared.wait.as_ref().and_then(|wait| wait.choice);
        let budget = handover::budget(prepared.window);
        let made = if missed.is_empty() {
            None
        } else {
            let header =
                handover::header(&prepared.from, &prepared.to, missed.messages(), &file_text);
            let full = handover::full(&header, missed);
            let tokens = handover::tokens(&full);
            let summary = prepared.wait.as_ref().and_then(|wait| wait.summary.clone());
            if tokens <= budget
                || (choice == Some(Choice::Everything)
                    && handover::fits_everything(tokens, prepared.window))
            {
                Some((full, How::Full))
            } else if choice == Some(Choice::Summarize) && summary.is_some() {
                let summary = summary.unwrap_or_default();
                Some((
                    handover::summarized(&header, &prepared.from, &summary),
                    How::Summarized(prepared.from.clone()),
                ))
            } else if choice == Some(Choice::Shorten) || matches!(opening, Opening::Autonomous(_)) {
                Some((
                    handover::shortened(&header, missed, &prepared.files, &file_text, budget),
                    How::Shortened,
                ))
            } else if is_command(text) && prepared.wait.is_none() {
                // A command alone never raises the card: it runs where the
                // chat runs now, and the switch waits for a message.
                return Ok(Gate::Stay);
            } else {
                return self
                    .hold(chat, text, start, attachments, prepared.wait)
                    .await;
            }
        };
        if made.is_some() {
            self.write_transcript(record, &file).await?;
        }
        // The old agent's session ends here; it's parked for switching back.
        {
            let _launching = old.launching.lock().await;
            self.detach(old).await;
        }
        // The new session takes the chat, locked, before the switch is
        // written: a Send that reads the new agent waits for this turn to
        // run, then joins the queue.
        // Under the old one's state lock: a row stored through it is in
        // what the new one counts from (`store_message`).
        let rows = old.state.lock().await;
        let fresh = self.record(chat).await?;
        let session = ChatService::new_session(&fresh, parse_backend(&fresh.agent)?);
        let sending = Arc::clone(&session.sending).lock_owned().await;
        lock(&self.sessions).insert(chat, Arc::clone(&session));
        drop(rows);
        // The new agent names the chat; nothing could end the old one's run.
        old.naming_ended.cancel();
        let seen = prepared.seen;
        let catch_up = made.as_ref().map(|(text, _)| text.clone());
        let dequeue = start.dequeue;
        let applied = self
            .store
            .write(move |ctx| {
                // The message left the queue while the old agent ended (it
                // was deleted): without it nothing starts, so the switch
                // waits for the next message (#441).
                if let Some(id) = dequeue
                    && !turns::queue(ctx.conn(), chat)?
                        .iter()
                        .any(|item| item.id == id)
                {
                    // Its card has nothing to ask about any more.
                    backends::release(ctx, chat)?;
                    return Ok(None);
                }
                let applied = backends::apply(ctx, chat, seen, catch_up.as_deref())?.is_some();
                if applied {
                    backends::discard_wait(ctx, chat)?;
                }
                Ok(Some(applied))
            })
            .await;
        if !matches!(applied, Ok(Some(true))) {
            // Not switched: the next Send makes the session of the agent
            // the chat runs on. Not while a message is stored through this
            // one (`store_message`).
            let _state = session.state.lock().await;
            let mut sessions = lock(&self.sessions);
            if sessions
                .get(&chat)
                .is_some_and(|s| Arc::ptr_eq(s, &session))
            {
                sessions.remove(&chat);
            }
            drop(sessions);
            drop(sending);
            return match applied {
                Err(error) => Err(error.into()),
                Ok(None) => Err(StoreError::Refused("the message left the queue").into()),
                Ok(Some(_)) => Ok(Gate::Retry),
            };
        }
        self.follow_children(chat).await;
        if let Some((text, how)) = made {
            *lock(&session.caught_up) =
                Some(handover::marker(missed.messages(), &how, &text, &file_text));
        }
        Ok(Gate::Switched(session, sending))
    }

    /// Holds the message at the head of the queue until the user answers
    /// the card; the chat waits for them.
    async fn hold(
        &self,
        chat: ChatId,
        text: &str,
        start: &TurnStart,
        attachments: &[AttachmentRef],
        wait: Option<Wait>,
    ) -> Result<Gate, ChatError> {
        let text = text.to_owned();
        let attachments = attachments.to_vec();
        let dequeue = start.dequeue;
        let delivery = start.delivery;
        let from_user = start.from_user;
        let mut wait = wait.unwrap_or_default();
        let summarized = wait.choice == Some(Choice::Summarize);
        wait.choice = None;
        wait.summarizing_from = None;
        let id = self
            .store
            .write(move |ctx| {
                // As in `start_turn`: what can't run isn't taken, so its
                // sender hears that it can't be delivered.
                let record = chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
                if !aitvaras_store::ops::project_is_live(ctx.conn(), record.project)? {
                    return Err(StoreError::NotFound("project"));
                }
                // The card forgets its summary here, so the pause that came
                // with one ends here too: no later answer knows of it.
                if summarized {
                    end_summary_pause(ctx, chat)?;
                }
                // A newer message while one already waits for the card (a
                // stopped chat): it queues behind that one, which keeps
                // the card.
                let held = wait.queued.filter(|held| {
                    Some(*held) != dequeue
                        && turns::queue(ctx.conn(), chat)
                            .is_ok_and(|queue| queue.iter().any(|item| item.id == *held))
                });
                if held.is_some() && dequeue.is_none() {
                    if let Some(delivery) = delivery
                        && !turns::mark_delivered(ctx, chat, delivery)?
                    {
                        return Err(StoreError::Refused(super::flow::ALREADY_DELIVERED));
                    }
                    if from_user
                        && chats::get(ctx.conn(), chat)?.is_some_and(|r| r.automation_paused)
                    {
                        // A Send resumes a stopped chat, as everywhere.
                        turns::pause_automation(ctx, chat, false)?;
                    }
                    let id = turns::enqueue_with(ctx, chat, &text, &attachments)?;
                    backends::set_wait(ctx, chat, &wait.json())?;
                    chats::set_status(ctx, chat, ChatStatus::NeedsYou, None)?;
                    return Ok(id);
                }
                let id = match dequeue {
                    // Given back meanwhile (Cancel right after another
                    // answer): there is nothing to hold a card for.
                    Some(id)
                        if !turns::queue(ctx.conn(), chat)?
                            .iter()
                            .any(|item| item.id == id) =>
                    {
                        return Err(StoreError::Refused("the message left the queue"));
                    }
                    Some(id) => id,
                    None => {
                        if let Some(delivery) = delivery
                            && !turns::mark_delivered(ctx, chat, delivery)?
                        {
                            return Err(StoreError::Refused(super::flow::ALREADY_DELIVERED));
                        }
                        turns::enqueue_with(ctx, chat, &text, &attachments)?
                    }
                };
                wait.queued = Some(id);
                backends::discard_wait(ctx, chat)?;
                backends::hold(ctx, chat, &wait.json())?;
                Ok(id)
            })
            .await?;
        Ok(Gate::Held(id))
    }

    /// Before the agent starts: where it can't go on with the chat's
    /// session ([`crate::Launcher::can_resume`]), the chat starts a new one
    /// and tells it the chat so far, without `current`, which comes next. A
    /// handover over its budget is shortened without a question: the user
    /// chose no other agent, so there is nothing to decide.
    pub(super) async fn renew_session(
        &self,
        session: &Session,
        record: &mut ChatRecord,
        mode: LaunchMode,
        current: InputId,
    ) -> Result<(), ChatError> {
        let Some(native) = record.session.clone() else {
            return Ok(());
        };
        let chat = record.id;
        let folder = self
            .chat_folder(chat, record.project)
            .await
            .map_err(ChatError::GitState)?;
        let folder = super::real_folder(&folder)
            .await
            .map_err(ChatError::Invalid)?;
        let usable = self
            .launcher
            .can_resume(session.kind, &folder, mode, chat, &native);
        if usable.await {
            return Ok(());
        }
        let fresh = self.record(chat).await?;
        let last = fresh.rows;
        let mut all = self
            .read(move |store| store.read(|conn| rows(conn, chat, 1, last)))
            .await?;
        if let Some(at) = all
            .iter()
            .rposition(|row| matches!(row, Row::User { input, .. } if *input == current))
        {
            all.truncate(at);
        }
        let missed = Missed::read(&all);
        let (agent, model) = (record.running_agent().to_owned(), record.running_model().0);
        let window = self
            .read(move |store| store.read(|conn| backends::window(conn, &agent, &model)))
            .await?;
        let file =
            crate::attachments::chat_dir(self.attachments().root(), chat).join(TRANSCRIPT_FILE);
        let file_text = file.display().to_string();
        let mut marker = None;
        if !missed.is_empty() {
            self.write_transcript(&fresh, &file).await?;
            let header = handover::renewed_header(missed.messages(), &file_text);
            let budget = handover::budget(window);
            let full = handover::full(&header, &missed);
            let (text, how) = if handover::tokens(&full) <= budget {
                (full, How::Full)
            } else {
                let short =
                    handover::shortened(&header, &missed, &missed.files, &file_text, budget);
                (short, How::Shortened)
            };
            marker = Some((
                handover::marker(missed.messages(), &how, &text, &file_text),
                text,
            ));
        }
        let text = marker.as_ref().map(|(_, text)| text.clone());
        self.store
            .write(move |ctx| {
                chats::forget_session(ctx, chat)?;
                if let Some(text) = &text {
                    backends::set_catch_up(ctx, chat, text, 0)?;
                }
                Ok(())
            })
            .await?;
        record.session = None;
        if let Some((marker, _)) = marker {
            // This turn's message is already in the chat.
            let mut state = session.state.lock().await;
            state.transcript.add_marker(marker);
            let _ = self.flush(session, &mut state).await;
        }
        Ok(())
    }

    /// Writes the whole transcript into the chat's folder, where the new
    /// agent can read it.
    async fn write_transcript(
        &self,
        record: &ChatRecord,
        file: &std::path::Path,
    ) -> Result<(), ChatError> {
        let chat = record.id;
        let last = record.rows;
        let title = record.title.clone();
        let all = self
            .read(move |store| store.read(|conn| rows(conn, chat, 1, last)))
            .await?;
        let store = self.attachments().clone();
        let file = file.to_owned();
        blocking(move || {
            let text = handover::transcript_markdown(&title, &all, |attachment| {
                store.original(chat, attachment).map_or_else(
                    || attachment.name.clone(),
                    |path| path.display().to_string(),
                )
            });
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)
                    .map_err(|e| crate::attachments::AttachmentError::Storage(e.to_string()))?;
            }
            let temporary = file.with_extension("md.part");
            std::fs::write(&temporary, text)
                .map_err(|e| crate::attachments::AttachmentError::Storage(e.to_string()))?;
            std::fs::rename(&temporary, &file)
                .map_err(|e| crate::attachments::AttachmentError::Storage(e.to_string()))?;
            Ok(())
        })
        .await
        .map_err(|error| {
            ChatError::Invalid(format!(
                "Couldn't write the chat's transcript for the new agent: {error}"
            ))
        })
    }

    /// Whether the chat only waits for the answer to its over-budget card:
    /// it counts as working, but no turn runs. The summary's turn is one,
    /// and so is a turn the old agent started itself at the card, also
    /// while that one waits for the user: the session knows an open turn.
    /// Unreadable counts as a turn running, as the status alone says.
    pub(super) async fn waits_at_card(&self, session: &Session, record: &ChatRecord) -> bool {
        let (chat, status) = (record.id, record.status);
        if status != ChatStatus::NeedsYou || session.state.lock().await.edit_turn.is_some() {
            return false;
        }
        self.read(move |store| store.read(|conn| Wait::read(conn, chat)))
            .await
            .ok()
            .flatten()
            .is_some_and(|wait| !wait.summarizing(status))
    }

    /// Whether a message of the chat is held for its over-budget card,
    /// from Send until it is sent on or given back, the summary included.
    /// With the held message deleted from the queue, the card counts while
    /// it waits for its answer, and after it as long as anything is queued.
    pub(super) async fn held_for_handover(&self, record: &ChatRecord) -> Result<bool, ChatError> {
        let (chat, status) = (record.id, record.status);
        self.read(move |store| {
            store.read(|conn| {
                if Wait::read(conn, chat)?.is_none() {
                    return Ok(false);
                }
                if status == ChatStatus::NeedsYou {
                    return Ok(true);
                }
                // Whatever is queued was sent behind the card, in the
                // old mode: all of it counts, not only the held message.
                Ok(!turns::queue(conn, chat)?.is_empty())
            })
        })
        .await
        .map_err(Into::into)
    }

    /// The user's answer to the over-budget card. Cancel returns the
    /// message for the editor.
    pub async fn answer_handover(
        self: &Arc<Self>,
        chat: ChatId,
        answer: HandoverAnswer,
    ) -> Result<Option<Returned>, ChatError> {
        self.answer_handover_unless(chat, answer, None).await
    }

    /// Asks for no summary once the user stopped the chat after the
    /// revision in `unless_stopped`.
    pub(super) async fn answer_handover_unless(
        self: &Arc<Self>,
        chat: ChatId,
        answer: HandoverAnswer,
        unless_stopped: Option<i64>,
    ) -> Result<Option<Returned>, ChatError> {
        // Serialized with turn starts and with other answers.
        let (session, sending) = self.locked_session(chat).await?;
        // Read under the lock: what an earlier answer did is seen, so a
        // second one (a double click, another device) never works from
        // the card as it was.
        let record = self.record(chat).await?;
        let wait = self
            .read(move |store| store.read(|conn| Wait::read(conn, chat)))
            .await?
            .ok_or(ChatError::NotFound("message waiting for a handover choice"))?;
        if wait.summarizing(record.status) {
            return Err(ChatError::Busy);
        }
        // A turn is open: one the old agent started itself at the card
        // (#425), or the held message's own after an earlier answer. The
        // answer would end the agent mid-turn, with what it asked and did.
        if session.state.lock().await.edit_turn.is_some() {
            return Err(ChatError::Invalid(
                "The agent is still working. Answer the card when its turn has ended.".into(),
            ));
        }
        match answer {
            HandoverAnswer::Cancel => {
                let queued = wait.queued;
                let summarized = wait.choice == Some(Choice::Summarize);
                let taken = self
                    .store
                    .write(move |ctx| {
                        let item = match queued {
                            Some(id) => turns::queue(ctx.conn(), chat)?
                                .into_iter()
                                .find(|item| item.id == id),
                            None => None,
                        };
                        if let Some(item) = &item {
                            turns::dequeue(ctx, chat, item.id)?;
                        }
                        backends::release(ctx, chat)?;
                        if summarized {
                            end_summary_pause(ctx, chat)?;
                        }
                        // The summary's CLI ended or didn't start, or the app
                        // did: with the card answered that must not stop what
                        // waits behind it. Only the user's own Stop does.
                        // With nothing to go on, a lost turn of the agent's
                        // own keeps its Retry.
                        let goes_on = summarized || !turns::queue(ctx.conn(), chat)?.is_empty();
                        if goes_on
                            && chats::get(ctx.conn(), chat)?.is_some_and(|r| {
                                matches!(r.status, ChatStatus::Failed | ChatStatus::Stopped)
                                    && !r.automation_paused
                            })
                        {
                            chats::set_status(ctx, chat, ChatStatus::Idle, None)?;
                        }
                        Ok(item)
                    })
                    .await?;
                drop(sending);
                self.kick_queue(chat);
                let Some(item) = taken else {
                    return Ok(None);
                };
                let store = self.attachments().clone();
                let attachments = item.attachments.clone();
                let _ = blocking(move || {
                    store.restore(chat, &attachments);
                    Ok(())
                })
                .await;
                Ok(Some(Returned {
                    text: item.text,
                    attachments: item.attachments,
                }))
            }
            HandoverAnswer::Send(Choice::Summarize) => {
                let rec = record.clone();
                if let Some(reason) = self
                    .read(move |store| store.read(|conn| summarize_blocked(conn, &rec)))
                    .await?
                {
                    return Err(ChatError::Invalid(format!("{reason}: it can't summarize.")));
                }
                let rec = record.clone();
                let titles = self
                    .read(move |store| store.read(|conn| prepare(conn, &rec, false)))
                    .await?;
                let mut next = wait.clone();
                next.choice = Some(Choice::Summarize);
                next.summarizing_from = Some(record.rows);
                next.summary = None;
                next.failed = None;
                let asked = next.clone();
                let asks = self
                    .store
                    .write(move |ctx| {
                        let stopped = chats::get(ctx.conn(), chat)?
                            .zip(unless_stopped)
                            .is_some_and(|(now, last)| now.stop_revision > last);
                        if stopped {
                            return Ok(false);
                        }
                        backends::set_wait(ctx, chat, &next.json())?;
                        // The user's answer resumes a stopped chat; the
                        // message waits for the summary, not the user.
                        turns::pause_automation(ctx, chat, false)?;
                        turns::set_queue_paused(ctx, chat, true)?;
                        chats::set_status(ctx, chat, ChatStatus::Idle, None)?;
                        Ok(true)
                    })
                    .await?;
                drop(sending);
                if !asks {
                    return Ok(None);
                }
                if let Err(error) = self
                    .note_unless(
                        chat,
                        &summary_prompt(&titles.from, &titles.to),
                        unless_stopped,
                    )
                    .await
                {
                    let mut back = wait;
                    back.summarizing_from = None;
                    back.failed = Some(error.to_string());
                    self.store
                        .write(move |ctx| {
                            if !replace_wait(ctx, chat, &asked, &back)? {
                                return Ok(());
                            }
                            end_summary_pause(ctx, chat)?;
                            chats::set_status(ctx, chat, ChatStatus::NeedsYou, None)
                        })
                        .await?;
                    return Err(error);
                }
                Ok(None)
            }
            HandoverAnswer::Send(choice) => {
                if choice == Choice::Everything {
                    let state = self
                        .read(move |store| store.read(|conn| handover_state(conn, &record)))
                        .await?;
                    if !state.is_some_and(|state| state.everything) {
                        return Err(ChatError::Invalid(
                            "Everything doesn't fit the new model's context window.".into(),
                        ));
                    }
                }
                let mut next = wait;
                next.choice = Some(choice);
                // No summary goes with this choice, also after a lost one.
                next.summarizing_from = None;
                self.store
                    .write(move |ctx| {
                        backends::set_wait(ctx, chat, &next.json())?;
                        // The user's answer resumes a stopped chat.
                        turns::pause_automation(ctx, chat, false)?;
                        chats::set_status(ctx, chat, ChatStatus::Idle, None)
                    })
                    .await?;
                drop(sending);
                self.kick_queue(chat);
                Ok(None)
            }
        }
    }

    /// A turn ended. With a summary for the new agent: keeps the old
    /// agent's answer and sends the waiting message, or brings the card
    /// back. With a switch waiting and nothing to send: the old agent
    /// stops, so its wake-ups fire on the new one.
    pub(super) async fn switch_turn_ended(
        self: &Arc<Self>,
        session: &Arc<Session>,
        outcome: &TurnOutcome,
    ) {
        let chat = session.chat;
        let Ok(Some(wait)) = self
            .read(move |store| store.read(|conn| Wait::read(conn, chat)))
            .await
        else {
            if let Ok(record) = self.record(chat).await
                && record.switch_pending()
            {
                let queued = self
                    .read(move |store| store.read(|conn| turns::queue(conn, chat)))
                    .await
                    .unwrap_or_default();
                if queued.is_empty() {
                    // Not from here: this runs in the session's own event
                    // task, which detaching aborts and waits for.
                    let service = Arc::clone(self);
                    self.runtime
                        .spawn(async move { service.park_idle(chat).await });
                }
            }
            return;
        };
        let Some(from) = wait.summarizing_from.filter(|_| wait.summary.is_none()) else {
            return;
        };
        let Ok(record) = self.record(chat).await else {
            return;
        };
        let summary = if *outcome == TurnOutcome::Completed {
            self.read(move |store| store.read(|conn| rows(conn, chat, from + 1, record.rows)))
                .await
                .ok()
                .and_then(|rows| {
                    rows.into_iter().rev().find_map(|row| match row {
                        Row::Assistant {
                            text,
                            commentary: false,
                            ..
                        } if !text.trim().is_empty() => Some(text),
                        _ => None,
                    })
                })
        } else {
            None
        };
        let mut next = wait.clone();
        let resume = summary.is_some();
        match summary {
            Some(summary) => next.summary = Some(summary),
            None => {
                next.summarizing_from = None;
                next.failed = Some(match outcome {
                    TurnOutcome::Completed => "The summary came back empty.".into(),
                    TurnOutcome::UsageLimit { .. } => "The usage limit stopped the summary.".into(),
                    TurnOutcome::Interrupted => "The summary was stopped.".into(),
                    TurnOutcome::Failed(_) => "The summary failed.".into(),
                });
            }
        }
        let _ = self
            .store
            .write(move |ctx| {
                if !replace_wait(ctx, chat, &wait, &next)? {
                    return Ok(());
                }
                if resume {
                    turns::set_queue_paused(ctx, chat, false)
                } else {
                    chats::set_status(ctx, chat, ChatStatus::NeedsYou, None)
                }
            })
            .await;
        if resume {
            self.kick_queue(chat);
        }
    }

    /// "Continue with…" at the usage limit: the same switch, on the new
    /// agent's model for this project, then Continue. Auto-continue is
    /// off: the chat doesn't go back.
    pub(super) async fn switch_for_continue(
        &self,
        chat: ChatId,
        backend: Backend,
    ) -> Result<(), ChatError> {
        self.check_account(&backend).await?;
        let record = self.record(chat).await?;
        let (model, effort) = self
            .new_chat_model(record.project, &backend, &StartOptions::default())
            .await?;
        self.check_restricted(chat, &backend, &model).await?;
        let kind = self.kind_of(&backend, &model).await;
        let name = backend.name();
        let (_session, sending) = self.locked_session(chat).await?;
        self.store
            .write(move |ctx| {
                backends::pick(ctx, chat, &name, &model, &effort)?;
                chats::follow(ctx, chat, &kind, true)?;
                // Back to the agent the chat runs on: no switch, so no
                // card, as when that agent is picked (#443). The message
                // it held goes after the continued turn, as it is.
                let record = chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
                if !record.switch_pending()
                    && let Some(wait) = backends::release(ctx, chat)?
                {
                    // As in `set_agent`: the held message goes after the
                    // continued turn, also when the chat was stopped.
                    resume_for_held(ctx, chat, &wait)?;
                }
                turns::cancel_auto_continue(ctx, chat).map(|_| ())
            })
            .await?;
        self.follow_children(chat).await;
        drop(sending);
        self.park_idle(chat).await;
        Ok(())
    }

    /// The provider acknowledged `input`: a catch-up sent with it is
    /// delivered (chat.md: the watermark advances only now).
    pub(super) async fn catch_up_acknowledged(
        &self,
        session: &Session,
        input: aitvaras_agents::InputId,
    ) {
        let Some((_, text)) = lock(&session.catch_up_sent).take_if(|(id, _)| *id == input) else {
            return;
        };
        let chat = session.chat;
        let _ = self
            .store
            .write(move |ctx| backends::acknowledged(ctx, chat, &text))
            .await;
    }

    /// Remembers the context window the running CLI reported for its model.
    pub(super) async fn remember_window(&self, session: &Session, window: u64) {
        let Some((model, _)) = lock(&session.launched_model).clone() else {
            return;
        };
        let agent = session.backend.name();
        let _ = self
            .store
            .write(move |ctx| backends::save_window(ctx, &agent, &model, window))
            .await;
    }
}

/// A slash command alone ("/compact", "/status now"), not a message that
/// starts with a path ("/var/log/build.log has the errors").
fn is_command(text: &str) -> bool {
    let Some(rest) = text.trim_start().strip_prefix('/') else {
        return false;
    };
    let name = rest.split_whitespace().next().unwrap_or("");
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ':')
}

#[cfg(test)]
mod command_tests {
    use super::{ChatStatus, Wait, is_command};

    #[test]
    fn a_failed_summary_is_not_being_written() {
        let failed = Wait {
            summarizing_from: Some(4),
            failed: Some("it couldn't start".into()),
            ..Wait::default()
        };
        assert!(!failed.summarizing(ChatStatus::Idle));
        let running = Wait {
            summarizing_from: Some(4),
            ..Wait::default()
        };
        assert!(running.summarizing(ChatStatus::Running));
        assert!(!running.summarizing(ChatStatus::Stopped), "lost");
        assert_eq!(
            running.settled(ChatStatus::Stopped).failed.as_deref(),
            Some(super::SUMMARY_LOST)
        );
    }

    #[test]
    fn commands_and_paths() {
        assert!(is_command("/compact"));
        assert!(is_command("  /status now"));
        assert!(is_command("/plugin:run x"));
        assert!(!is_command("/var/log/build.log has the errors"));
        assert!(!is_command("/tmp/x.txt"));
        assert!(!is_command("/"));
        assert!(!is_command("compact"));
    }
}

#[cfg(test)]
mod wait_tests {
    use super::*;

    /// #489: a card the user released meanwhile, or that changed, isn't
    /// written back: with no switch pending nobody could ever answer it.
    #[tokio::test]
    async fn a_card_is_written_back_only_as_it_was_seen() {
        let dir = tempfile::tempdir().unwrap();
        let store = aitvaras_store::Store::open(aitvaras_store::StoreConfig {
            path: dir.path().join("core.sqlite"),
            clock: aitvaras_testkit::ManualClock::new(),
            ids: aitvaras_testkit::SequentialIds::new(),
            readers: 1,
        })
        .unwrap();
        let chat = ChatId::from_slice(Uuid::from_u128(7).as_bytes()).unwrap();
        let seen = Wait {
            queued: Some(Uuid::from_u128(8)),
            choice: Some(Choice::Summarize),
            ..Wait::default()
        };
        let failed = Wait {
            failed: Some("timeout".into()),
            ..seen.clone()
        };
        store
            .write(move |ctx| {
                chats::create(
                    ctx,
                    &chats::NewChat::by_user(
                        chat,
                        aitvaras_model::ProjectId::GENERAL,
                        "claude",
                        "Hello",
                    ),
                )?;
                assert!(!replace_wait(ctx, chat, &seen, &failed)?);
                assert_eq!(Wait::read(ctx.conn(), chat)?, None);
                backends::set_wait(ctx, chat, &seen.json())?;
                assert!(replace_wait(ctx, chat, &seen, &failed)?);
                assert_eq!(Wait::read(ctx.conn(), chat)?.as_ref(), Some(&failed));
                assert!(!replace_wait(ctx, chat, &seen, &seen)?);
                assert_eq!(Wait::read(ctx.conn(), chat)?, Some(failed));
                Ok(())
            })
            .await
            .unwrap();
    }
}

//! Whether a running turn still gives a sign of life (chat.md, "Is it
//! really working?").

use aitvaras_contain::Caught;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use aitvaras_agents::transcript::{Marker, Row};
use aitvaras_agents::{Agent, AgentEvent, AgentKind, FailureKind, RetryCause, TurnOutcome};
use aitvaras_model::{ChatId, Notification, NotificationKind};
use aitvaras_store::StoreError;
use aitvaras_store::chats::{self, ChatRecord, ChatStatus};
use aitvaras_store::turns::AttemptKind;
use aitvaras_store::{Change, turns};
use tokio::time::Instant;

use super::reconnect::{Outage, Step};
use super::switch::{HandoverAnswer, Wait};
use super::{ChatError, ChatService, Live, Session, lock};
use crate::handover::Choice;

/// Silence shorter than this is normal.
pub const QUIET_AFTER: Duration = Duration::from_secs(120);
/// How often a turn in trouble is looked at: its CLI may say something no
/// event carries.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// How long a stopped turn gets to end before its process does.
pub(super) const STOP_WAIT: Duration = Duration::from_secs(5);
/// Notices that can follow a turn's stop.
const MAX_NOTICES: u64 = 20;

/// Why a turn doesn't get on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StuckKind {
    /// Nothing came from the agent for [`QUIET_AFTER`], and no command runs.
    Silent,
    /// The device is offline; the chat goes on after it.
    Offline,
    /// The agent can't reach its provider and tries again.
    Network,
    /// The provider answers with errors, and the agent tries again.
    Provider,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stuck {
    pub kind: StuckKind,
    /// Since when, in Unix milliseconds.
    pub since_ms: u64,
}

impl StuckKind {
    /// What to say about it; a silent agent is told by a counter instead.
    pub fn note(self, agent: AgentKind) -> Option<String> {
        match self {
            StuckKind::Silent => None,
            StuckKind::Offline => Some("No network. Continues when you're back online".into()),
            StuckKind::Network => Some("No network. Waiting to reconnect".into()),
            StuckKind::Provider => {
                let provider = match agent {
                    AgentKind::Claude => "Anthropic",
                    AgentKind::Codex => "OpenAI",
                    AgentKind::Pi => "The model server",
                };
                Some(format!("{provider} isn't responding, retrying"))
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Retrying {
    kind: StuckKind,
    since: Instant,
    /// The newest attempt.
    at: Instant,
}

/// The running turn's signs of life. Counted on a clock that stands still
/// while the device sleeps, so sleep is no silence.
#[derive(Debug, Default)]
pub(super) struct Pulse {
    /// The newest sign; `None` while no turn runs.
    life: Option<Instant>,
    /// Calls that run. Their end is an event.
    calls: HashSet<String>,
    compacting: bool,
    retrying: Option<Retrying>,
    /// The user was told about this one.
    said: bool,
    /// The provider's newest answer in this turn, or the turn's start. The
    /// same one counts once: it says nothing about a later try.
    answer: Option<Instant>,
    pub(super) outage: Outage,
}

impl Pulse {
    pub(super) fn begin(&mut self, offline: bool, now: Instant) {
        *self = Pulse {
            life: Some(now),
            answer: Some(now),
            outage: self.outage.next_turn(offline, now),
            ..Pulse::default()
        };
    }

    pub(super) fn end(&mut self) {
        *self = Pulse {
            outage: std::mem::take(&mut self.outage),
            ..Pulse::default()
        };
    }

    pub(super) fn event(&mut self, event: &AgentEvent, now: Instant) {
        if self.life.is_none() {
            return;
        }
        if let AgentEvent::Retrying { cause } = event {
            let kind = match cause {
                RetryCause::Network => StuckKind::Network,
                RetryCause::Provider => {
                    // An error is an answer, too.
                    self.outage.answered(now);
                    StuckKind::Provider
                }
            };
            let since = self.retrying.map_or(now, |retrying| retrying.since);
            self.retrying = Some(Retrying {
                kind,
                since,
                at: now,
            });
            return;
        }
        match event {
            AgentEvent::ToolStarted { call, .. } => {
                self.calls.insert(call.clone());
            }
            AgentEvent::ToolFinished { call, .. } => {
                self.calls.remove(call);
            }
            AgentEvent::Compacting { running } => self.compacting = *running,
            AgentEvent::Compacted { .. } => self.compacting = false,
            _ => {}
        }
        self.life = Some(now);
        self.retrying = None;
    }

    /// The CLI said something, maybe without an event.
    pub(super) fn sign(&mut self, at: Option<Instant>) {
        let (Some(life), Some(at)) = (&mut self.life, at) else {
            return;
        };
        *life = at.max(*life);
        self.retrying = self.retrying.filter(|retrying| retrying.at >= at);
    }

    /// The provider answered, in this turn.
    pub(super) fn answered(&mut self, at: Option<Instant>) {
        if let (Some(last), Some(at)) = (self.answer, at)
            && at > last
        {
            self.answer = Some(at);
            self.outage.answered(at);
        }
    }

    /// Whether the network matters to the chat now.
    pub(super) fn needs_network(&self) -> bool {
        self.life.is_some() || self.outage.held.is_some()
    }

    /// The agent's word isn't awaited: a call runs, or `busy`.
    fn waits(&self, busy: bool) -> bool {
        busy || self.compacting || !self.calls.is_empty()
    }

    /// What an outage asks for now.
    pub(super) fn reconnect(&mut self, busy: bool, after: Duration, now: Instant) -> Step {
        if self.life.is_some() && self.waits(busy) {
            self.life = Some(now);
            return Step::Nothing;
        }
        self.outage.step(self.life, after, now)
    }

    /// The last try failed: the button shows, and one notification comes.
    pub(super) fn give_up(&mut self) {
        self.outage.gave_up = true;
        self.outage.owed = None;
        self.said = true;
    }

    /// Since when the turn is silent in an outage. A few seconds pass first:
    /// what was on its way still comes. `None` when only the user goes on.
    fn offline(&self, busy: bool, after: Duration, now: Instant) -> Option<Instant> {
        let since = self.outage.offline.filter(|_| !self.outage.gave_up)?;
        let quiet = now.saturating_duration_since(since.max(self.life?));
        (!self.waits(busy) && quiet >= after / 4).then_some(since)
    }

    /// `busy`: the turn waits for something that isn't the agent.
    fn stuck(&mut self, busy: bool, after: Duration, now: Instant) -> Option<(StuckKind, Instant)> {
        let life = self.life?;
        let waits = self.waits(busy);
        let stuck = if self.outage.gave_up && !waits {
            Some((StuckKind::Silent, life))
        } else if let Some(retrying) = self.retrying {
            Some((retrying.kind, retrying.since))
        } else if waits {
            self.life = Some(now);
            None
        } else {
            (now.saturating_duration_since(life) >= after).then_some((StuckKind::Silent, life))
        };
        self.said &= stuck.is_some();
        stuck
    }

    /// Whether the user hears of it now: once, when it lasts.
    fn say(&mut self, since: Instant, after: Duration, now: Instant) -> bool {
        now.saturating_duration_since(since) >= after && !std::mem::replace(&mut self.said, true)
    }

    /// When to look again.
    pub(super) fn next(&self, after: Duration, now: Instant) -> Option<Instant> {
        let quiet = self.life? + after;
        Some(if self.retrying.is_some() || quiet <= now {
            now + LOOK_EVERY.min(after / 4)
        } else {
            quiet
        })
    }
}

/// While it lives, another click on Stop and continue does nothing.
pub(super) struct Stopping<'a>(&'a Session);

impl<'a> Stopping<'a> {
    /// `None` while another one is at work.
    pub(super) fn begin(session: &'a Session) -> Option<Self> {
        let taken = session.stopping.swap(true, Ordering::SeqCst);
        // Made only now: dropping one frees the chat for the next.
        (!taken).then(|| Stopping(session))
    }
}

impl Drop for Stopping<'_> {
    fn drop(&mut self) {
        self.0.stopping.store(false, Ordering::SeqCst);
    }
}

/// The turn waits for the user, the reviewer or a compaction, not for news.
pub(super) fn busy(live: &Live) -> bool {
    !live.open_requests.is_empty() || !live.reviewing_tools.is_empty() || live.compacting
}

impl ChatService {
    /// How long a turn may be silent, for tests.
    pub fn set_quiet_after(&self, after: Duration) {
        self.quiet_after_ms
            .store(after.as_millis() as u64, Ordering::Relaxed);
    }

    pub(super) fn quiet_after(&self) -> Duration {
        Duration::from_millis(self.quiet_after_ms.load(Ordering::Relaxed))
    }

    /// Compares the turn with what the chat shows, and tells the user when
    /// it stays stuck. It never stops a turn.
    pub(super) fn check_pulse(self: &Arc<Self>, session: &Session, agent: &dyn Agent) {
        let (now, after) = (Instant::now(), self.quiet_after());
        let busy = busy(&lock(&session.live));
        let (found, say) = {
            let mut pulse = lock(&session.pulse);
            pulse.sign(agent.last_sign());
            pulse.answered(agent.last_answer());
            let offline = pulse
                .offline(busy, self.reconnect_after(), now)
                .filter(|_| !agent.works_in_background());
            let found = match offline {
                Some(since) => Some((StuckKind::Offline, since)),
                None => pulse.stuck(busy, after, now),
            };
            let say = found.is_some_and(|(_, since)| pulse.say(since, after, now));
            (found, say)
        };
        let now_ms = self.store.now_ms();
        let stuck = found.map(|(kind, since)| Stuck {
            kind,
            since_ms: now_ms
                .saturating_sub(now.saturating_duration_since(since).as_millis() as u64),
        });
        {
            let mut live = lock(&session.live);
            // The two clocks differ by a little, and by more after sleep.
            let same = match (&live.stuck, &stuck) {
                (Some(old), Some(new)) => {
                    old.kind == new.kind && old.since_ms.abs_diff(new.since_ms) < 2_000
                }
                (None, None) => true,
                _ => false,
            };
            if !same {
                live.stuck = stuck;
                drop(live);
                self.store.announce(Change::Chat(session.chat));
                self.store.announce(Change::Chats);
            }
        }
        if let (true, Some((kind, _))) = (say, found) {
            self.say_stuck(session, kind);
        }
    }

    pub(super) fn end_pulse(&self, session: &Session) {
        lock(&session.pulse).end();
        if lock(&session.live).stuck.take().is_some() {
            self.store.announce(Change::Chat(session.chat));
            self.store.announce(Change::Chats);
        }
    }

    fn say_stuck(self: &Arc<Self>, session: &Session, kind: StuckKind) {
        let (store, engine, chat) = (self.store.clone(), Arc::clone(&self.engine), session.chat);
        let service = Arc::clone(self);
        let minutes = self.quiet_after().as_secs() / 60;
        let body = kind
            .note(session.kind)
            .unwrap_or_else(|| format!("No sign of life for {minutes} minutes"));
        if kind == StuckKind::Silent {
            let service = Arc::clone(self);
            self.runtime
                .spawn(async move { service.report_silent(chat, minutes).await });
        }
        self.runtime.spawn(async move {
            let read = move || store.read(|conn| chats::get(conn, chat));
            let Ok(Ok(Some(record))) = tokio::task::spawn_blocking(read).await else {
                return;
            };
            if record.status != ChatStatus::Running || service.live(chat).stuck.is_none() {
                return;
            }
            engine.notify(Notification {
                id: format!("stuck-{chat}"),
                title: record.title,
                body: format!("{body}."),
                kind: NotificationKind::Notice,
                chat: Some(chat),
                silent: false,
            });
        });
    }

    /// The button beside "No sign of life": ends the turn and its process,
    /// which may hang, and goes on in the same session, or with the message
    /// again if the agent never took it. Does nothing when the agent came
    /// back or the turn ended meanwhile.
    pub async fn stop_and_continue(self: &Arc<Self>, chat: ChatId) -> Result<(), ChatError> {
        let session = lock(&self.sessions).get(&chat).cloned();
        let Some(session) = session.filter(|session| lock(&session.live).stuck.is_some()) else {
            return Ok(());
        };
        // Also when the caller goes away halfway.
        let service = Arc::clone(self);
        let run = self.runtime.spawn(async move {
            let Some(_done) = Stopping::begin(&session) else {
                return Ok(());
            };
            service.stop_then_go_on(&session, false).await
        });
        match run.await {
            Ok(result) => result,
            Err(error) => Err(ChatError::Invalid(Caught::from(error).to_string())),
        }
    }

    /// `lost`: by itself, after an outage.
    pub(super) async fn stop_then_go_on(
        self: &Arc<Self>,
        session: &Arc<Session>,
        lost: bool,
    ) -> Result<(), ChatError> {
        let chat = session.chat;
        let before = self.record(chat).await?;
        // The user's Stop sets this before it counts, so one of the two
        // shows it.
        if lost && lock(&session.pulse).outage.stopped {
            return Ok(());
        }
        if lost && before.status != ChatStatus::Running {
            // It ended just now, which left its report to us unless the chat
            // goes on by itself. That is known once its end is through.
            drop(session.sending.lock().await);
            let goes_on = lock(&session.pulse).outage.held.is_some();
            if !goes_on {
                self.settle_held(chat, before.stop_revision).await;
            }
            return Ok(());
        }
        let status = before.status;
        let summarizes = self
            .read(move |store| store.read(|conn| Wait::read(conn, chat)))
            .await?
            .is_some_and(|wait| wait.summarizing(status));
        // Ours counts one. Any more is the user's own Stop, which wins.
        let ours = before.stop_revision + 1;
        let result = self
            .stop_and_go_on(session, lost, summarizes, &before)
            .await;
        self.settle_held(chat, ours).await;
        result
    }

    async fn stop_and_go_on(
        self: &Arc<Self>,
        session: &Arc<Session>,
        lost: bool,
        summarizes: bool,
        before: &ChatRecord,
    ) -> Result<(), ChatError> {
        let chat = session.chat;
        let ours = before.stop_revision + 1;
        let opened = {
            let state = session.state.lock().await;
            state.edit_turn.as_ref().map(|turn| turn.first_seq)
        };
        self.end_with_process(session, lost).await?;
        if self.record(chat).await?.stop_revision > ours {
            return Ok(());
        }
        // The old agent's summary for the new one: asks for it again. The
        // user's waiting message stays behind it.
        if summarizes {
            let stop = if lost {
                self.last_stop(chat).await?
            } else {
                None
            };
            let answer = HandoverAnswer::Send(Choice::Summarize);
            let asked = self.answer_handover_unless(chat, answer, Some(ours)).await;
            // The user's Stop meanwhile keeps its row.
            if let Some(stop) = stop
                && self.record(chat).await?.stop_revision == ours
            {
                self.restate_stop(session, stop, asked.is_ok()).await;
            }
            return asked.map(|_| ());
        }
        let went_on = self.go_on(session, opened, ours, lost).await;
        if lost {
            match &went_on {
                Ok(Some(stop)) => self.restate_stop(session, *stop, true).await,
                Ok(None) => {}
                Err(_) => {
                    let last = self.last_stop(chat).await?;
                    if let Some(stop) = last {
                        self.restate_stop(session, stop, false).await;
                    }
                }
            }
        }
        // Stop pauses the chat's automation and queue; this one goes on.
        if !before.automation_paused {
            self.store
                .write(move |ctx| {
                    let stopped = chats::get(ctx.conn(), chat)?
                        .is_none_or(|record| record.stop_revision > ours);
                    if stopped {
                        return Ok(());
                    }
                    turns::pause_automation(ctx, chat, false)
                })
                .await?;
            self.kick_queue(chat);
        }
        went_on.map(|_| ())
    }

    /// The row that ended the chat's turn, if one was stopped.
    async fn last_stop(&self, chat: ChatId) -> Result<Option<u64>, ChatError> {
        Ok(self
            .read(move |store| {
                store.read(|conn| {
                    let last = aitvaras_store::conversation::last_turn_row(conn, chat)?;
                    Ok(end_of(conn, chat, last)?.and_then(|(seq, row)| {
                        matches!(row, Row::Marker(Marker::Stopped(_))).then_some(seq)
                    }))
                })
            })
            .await?)
    }

    /// The turn that ended at `seq` wasn't stopped by the user.
    pub(super) async fn restate_stop(&self, session: &Session, seq: u64, went_on: bool) {
        let marker = if went_on {
            Marker::Reconnected
        } else {
            Marker::Stopped(TurnOutcome::Failed(FailureKind::Offline))
        };
        let mut state = session.state.lock().await;
        let index = seq.checked_sub(state.base + 1);
        if index.is_some_and(|index| state.transcript.restate_stop(index as usize, marker)) {
            let _ = self.flush(session, &mut state).await;
        }
    }

    /// A chat that shows a card for the user after its turn, such as a
    /// handover's, is active without one.
    async fn turn_is_open(&self, session: &Session) -> Result<bool, ChatError> {
        Ok(match self.record(session.chat).await?.status {
            ChatStatus::NeedsYou => session.state.lock().await.edit_turn.is_some(),
            status => status.is_active(),
        })
    }

    /// Ends the turn and its process, whether the CLI answers or not.
    async fn end_with_process(
        self: &Arc<Self>,
        session: &Arc<Session>,
        lost: bool,
    ) -> Result<(), ChatError> {
        let chat = session.chat;
        // A hung CLI may never answer the interrupt. Its process ends below,
        // and with it this wait.
        let mut stop = {
            let service = Arc::clone(self);
            self.runtime.spawn(async move {
                if lost {
                    service.stop_to_reconnect(chat).await
                } else {
                    service.stop(chat).await
                }
            })
        };
        let ended = tokio::time::timeout(STOP_WAIT, async {
            match (&mut stop).await {
                Ok(stopped) => stopped?,
                Err(error) => return Err(ChatError::Invalid(Caught::from(error).to_string())),
            }
            while self.turn_is_open(session).await? {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Ok(())
        })
        .await;
        if let Ok(result) = ended {
            result?;
        }
        {
            let _sending = session.sending.lock().await;
            let _launching = session.launching.lock().await;
            if !self.is_current(session) {
                // Replaced meanwhile, which ended its process and its turn.
                return Ok(());
            }
            self.detach(session).await;
            if self.turn_is_open(session).await? {
                self.end_turn(
                    session,
                    Some(Marker::Stopped(TurnOutcome::Interrupted)),
                    ChatStatus::Stopped,
                )
                .await;
            }
        }
        Ok(())
    }

    /// Continues the turn that just ended, or sends its message again, unless
    /// the user stopped the chat after `revision`. Returns the row that ended
    /// the turn, if another one follows it now. `lost`: a turn that failed
    /// goes on, too.
    pub(super) async fn go_on(
        self: &Arc<Self>,
        session: &Arc<Session>,
        opened: Option<u64>,
        revision: i64,
        lost: bool,
    ) -> Result<Option<u64>, ChatError> {
        let chat = session.chat;
        // What a replacement stored is its own agent's, not this one's.
        if session.untouched.load(Ordering::SeqCst) && !self.replaced(session) {
            self.store
                .write(move |ctx| chats::forget_session(ctx, chat))
                .await?;
        }
        let has_session = self.record(chat).await?.session.is_some();
        let row = |json: &str| serde_json::from_str::<Row>(json).ok();
        let (last, stopped, taken) = self
            .read(move |store| {
                store.read(|conn| {
                    let last = aitvaras_store::conversation::last_turn_row(conn, chat)?;
                    let stopped = match end_of(conn, chat, last)? {
                        Some((seq, Row::Marker(Marker::Stopped(TurnOutcome::Interrupted)))) => {
                            Some(seq)
                        }
                        Some((
                            seq,
                            Row::Marker(Marker::Stopped(TurnOutcome::Failed(
                                FailureKind::Offline | FailureKind::Provider,
                            ))),
                        )) if lost => Some(seq),
                        _ => None,
                    };
                    let opening = match opened {
                        Some(seq) => chats::range(conn, chat, seq, seq)?.pop(),
                        None => None,
                    };
                    let taken = !matches!(
                        opening.and_then(|stored| row(&stored.json)),
                        Some(Row::User {
                            accepted: false,
                            ..
                        })
                    );
                    let has_input = turns::last_input(conn, chat)?.is_some();
                    Ok((last, stopped, (taken && has_session) || !has_input))
                })
            })
            .await?;
        let Some(stopped) = stopped else {
            // It finished in the last moment.
            return Ok(None);
        };
        let kind = if taken {
            AttemptKind::Continue
        } else {
            AttemptKind::Retry
        };
        match self.attempt(chat, last, kind, Some(revision)).await {
            Ok(began) => Ok(began.then_some(stopped)),
            Err(_) if self.record(chat).await?.stop_revision > revision => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// The row that ended the turn up to `last`. Notices about the turn follow
/// it.
fn end_of(
    conn: &rusqlite::Connection,
    chat: ChatId,
    last: u64,
) -> Result<Option<(u64, Row)>, StoreError> {
    let from = last.saturating_sub(MAX_NOTICES).max(1);
    Ok(chats::range(conn, chat, from, last)?
        .iter()
        .rev()
        .filter_map(|stored| Some((stored.seq, serde_json::from_str(&stored.json).ok()?)))
        .find(|(_, row)| !matches!(row, Row::Marker(Marker::Notice(_)))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aitvaras_agents::ToolStatus;
    use serde_json::Value;

    const AFTER: Duration = QUIET_AFTER;

    fn text() -> AgentEvent {
        AgentEvent::TextDelta {
            item: None,
            text: "a".into(),
        }
    }

    fn retry(cause: RetryCause) -> AgentEvent {
        AgentEvent::Retrying { cause }
    }

    fn started() -> (Pulse, impl Fn(u64) -> Instant) {
        let start = Instant::now();
        let mut pulse = Pulse::default();
        pulse.begin(false, start);
        (pulse, move |s| start + Duration::from_secs(s))
    }

    #[test]
    fn two_minutes_without_a_sign_are_silence_and_any_sign_ends_it() {
        let (mut pulse, at) = started();
        assert_eq!(pulse.next(AFTER, at(0)), Some(at(120)));
        pulse.event(&text(), at(10));
        assert_eq!(pulse.stuck(false, AFTER, at(129)), None);
        let silent = Some((StuckKind::Silent, at(10)));
        assert_eq!(pulse.stuck(false, AFTER, at(130)), silent);
        assert!(pulse.say(at(10), AFTER, at(130)));
        assert!(!pulse.say(at(10), AFTER, at(131)), "said once");
        assert_eq!(pulse.next(AFTER, at(130)), Some(at(131)));
        // Something no event carries.
        pulse.sign(Some(at(135)));
        assert_eq!(pulse.stuck(false, AFTER, at(136)), None);
        assert_eq!(pulse.stuck(false, AFTER, at(255)).unwrap().1, at(135));
        assert!(pulse.say(at(135), AFTER, at(255)), "a new one");
        pulse.end();
        assert_eq!(pulse.stuck(false, AFTER, at(999)), None);
        assert_eq!(pulse.next(AFTER, at(999)), None);
        pulse.event(&retry(RetryCause::Network), at(999));
        assert_eq!(pulse.stuck(false, AFTER, at(999)), None, "no turn runs");
    }

    #[test]
    fn a_running_call_or_an_open_card_is_no_silence() {
        let (mut pulse, at) = started();
        pulse.event(
            &AgentEvent::ToolStarted {
                call: "c".into(),
                name: "Bash".into(),
                input: Value::Null,
            },
            at(1),
        );
        assert_eq!(pulse.stuck(false, AFTER, at(4_000)), None);
        pulse.event(
            &AgentEvent::ToolFinished {
                call: "c".into(),
                status: ToolStatus::Succeeded,
                output: Value::Null,
            },
            at(4_010),
        );
        assert_eq!(pulse.stuck(false, AFTER, at(4_100)), None);
        assert_eq!(pulse.stuck(true, AFTER, at(9_000)), None);
        assert_eq!(pulse.stuck(false, AFTER, at(9_100)), None);
        assert!(pulse.stuck(false, AFTER, at(9_120)).is_some());
    }

    #[test]
    fn a_compaction_and_whatever_the_turn_waits_for_are_no_silence() {
        let (mut pulse, at) = started();
        pulse.event(&AgentEvent::Compacting { running: true }, at(1));
        assert_eq!(pulse.stuck(false, AFTER, at(900)), None);
        // It may also fail, without a Compacted.
        pulse.event(&AgentEvent::Compacting { running: false }, at(900));
        assert!(pulse.stuck(false, AFTER, at(1_020)).is_some());
        // Codex says only this.
        pulse.event(&AgentEvent::Compacting { running: true }, at(1_100));
        let done = AgentEvent::Compacted {
            trigger: aitvaras_agents::CompactTrigger::Auto,
            tokens_before: None,
        };
        pulse.event(&done, at(1_200));
        assert!(pulse.stuck(false, AFTER, at(1_320)).is_some());

        assert!(!busy(&Live::default()));
        assert!(busy(&Live {
            compacting: true,
            ..Live::default()
        }));
        let mut live = Live::default();
        live.reviewing_tools.push(super::super::ToolReview {
            key: 1,
            tool: "t".into(),
            title: "T".into(),
            reviewing: super::super::Reviewing {
                stage: aitvaras_review::Stage::Quick,
                started_ms: 1,
            },
        });
        assert!(busy(&live));
    }

    #[test]
    fn a_retry_shows_at_once_until_something_else_comes() {
        let (mut pulse, at) = started();
        pulse.event(&retry(RetryCause::Network), at(5));
        assert_eq!(
            pulse.stuck(false, AFTER, at(5)),
            Some((StuckKind::Network, at(5)))
        );
        assert!(!pulse.say(at(5), AFTER, at(5)), "it may pass");
        pulse.event(&retry(RetryCause::Provider), at(60));
        // What came before the newest attempt doesn't end it.
        pulse.sign(Some(at(59)));
        let stuck = pulse.stuck(false, AFTER, at(125));
        assert_eq!(stuck, Some((StuckKind::Provider, at(5))));
        assert!(pulse.say(at(5), AFTER, at(125)));
        pulse.event(&text(), at(126));
        assert_eq!(pulse.stuck(false, AFTER, at(126)), None);
        // The next try is open and the model's server answers: it responds.
        pulse.event(&retry(RetryCause::Provider), at(130));
        pulse.sign(Some(at(150)));
        assert_eq!(pulse.stuck(false, AFTER, at(150)), None);
    }
}

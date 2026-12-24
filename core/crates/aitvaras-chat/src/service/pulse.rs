//! Whether a running turn still gives a sign of life (chat.md, "Is it
//! really working?").

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use aitvaras_agents::transcript::{Marker, Row};
use aitvaras_agents::{Agent, AgentEvent, AgentKind, RetryCause, TurnOutcome};
use aitvaras_model::{ChatId, Notification, NotificationKind};
use aitvaras_store::chats::{self, ChatStatus};
use aitvaras_store::{Change, turns};
use tokio::time::Instant;

use super::{ChatError, ChatService, Session, lock};

/// Silence shorter than this is normal.
pub const QUIET_AFTER: Duration = Duration::from_secs(120);
/// How often a turn in trouble is looked at: its CLI may say something no
/// event carries.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// How long a stopped turn gets to end before its process does.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// Why a turn doesn't get on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StuckKind {
    /// Nothing came from the agent for [`QUIET_AFTER`], and no command runs.
    Silent,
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
            StuckKind::Network => Some("No network. Waiting to reconnect".into()),
            StuckKind::Provider => {
                let provider = match agent {
                    AgentKind::Claude => "Anthropic",
                    AgentKind::Codex => "OpenAI",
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
    retrying: Option<Retrying>,
    /// The user was told about this one.
    said: bool,
}

impl Pulse {
    pub(super) fn begin(&mut self, now: Instant) {
        *self = Pulse {
            life: Some(now),
            ..Pulse::default()
        };
    }

    pub(super) fn end(&mut self) {
        *self = Pulse::default();
    }

    pub(super) fn event(&mut self, event: &AgentEvent, now: Instant) {
        if self.life.is_none() {
            return;
        }
        if let AgentEvent::Retrying { cause } = event {
            let kind = match cause {
                RetryCause::Network => StuckKind::Network,
                RetryCause::Provider => StuckKind::Provider,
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
            _ => {}
        }
        self.life = Some(now);
        self.retrying = None;
    }

    /// The CLI said something, maybe without an event.
    fn sign(&mut self, at: Option<Instant>) {
        let (Some(life), Some(at)) = (&mut self.life, at) else {
            return;
        };
        *life = at.max(*life);
        self.retrying = self.retrying.filter(|retrying| retrying.at >= at);
    }

    /// `busy`: the turn waits for something that isn't the agent.
    fn stuck(&mut self, busy: bool, after: Duration, now: Instant) -> Option<(StuckKind, Instant)> {
        let life = self.life?;
        let stuck = if let Some(retrying) = self.retrying {
            Some((retrying.kind, retrying.since))
        } else if busy || !self.calls.is_empty() {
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
    pub(super) fn check_pulse(&self, session: &Session, agent: &dyn Agent) {
        let (now, after) = (Instant::now(), self.quiet_after());
        let busy = {
            let live = lock(&session.live);
            !live.open_requests.is_empty() || !live.reviewing_tools.is_empty() || live.compacting
        };
        let (found, say) = {
            let mut pulse = lock(&session.pulse);
            pulse.sign(agent.last_sign());
            let found = pulse.stuck(busy, after, now);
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

    fn say_stuck(&self, session: &Session, kind: StuckKind) {
        let (store, engine, chat) = (self.store.clone(), Arc::clone(&self.engine), session.chat);
        let minutes = self.quiet_after().as_secs() / 60;
        let body = kind
            .note(session.kind)
            .unwrap_or_else(|| format!("No sign of life for {minutes} minutes"));
        self.runtime.spawn(async move {
            let read = move || store.read(|conn| chats::get(conn, chat));
            let Ok(Ok(Some(record))) = tokio::task::spawn_blocking(read).await else {
                return;
            };
            if record.status != ChatStatus::Running {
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
    /// which may hang, and goes on in the same session. Does nothing when
    /// the agent came back or the turn ended meanwhile.
    pub async fn stop_and_continue(self: &Arc<Self>, chat: ChatId) -> Result<(), ChatError> {
        let session = lock(&self.sessions).get(&chat).cloned();
        let Some(session) = session.filter(|session| lock(&session.live).stuck.is_some()) else {
            return Ok(());
        };
        let was_paused = self.record(chat).await?.automation_paused;
        self.stop(chat).await?;
        let ended = tokio::time::timeout(STOP_WAIT, async {
            while self.record(chat).await?.status.is_active() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Ok::<_, ChatError>(())
        })
        .await;
        if let Ok(result) = ended {
            result?;
        }
        {
            let _sending = session.sending.lock().await;
            let _launching = session.launching.lock().await;
            self.detach(&session).await;
            if self.record(chat).await?.status.is_active() {
                self.end_turn(
                    &session,
                    Some(Marker::Stopped(TurnOutcome::Interrupted)),
                    ChatStatus::Stopped,
                )
                .await;
            }
        }
        let last = self
            .read(move |store| {
                store.read(|conn| {
                    let seq = aitvaras_store::conversation::last_turn_row(conn, chat)?;
                    Ok(chats::range(conn, chat, seq, seq)?.pop())
                })
            })
            .await?;
        // It may have finished in the last moment.
        let stopped = last.filter(|row| {
            matches!(
                serde_json::from_str::<Row>(&row.json),
                Ok(Row::Marker(Marker::Stopped(TurnOutcome::Interrupted)))
            )
        });
        let Some(row) = stopped else { return Ok(()) };
        self.continue_turn(chat, row.seq).await?;
        // Stop pauses the chat's automation and queue; this one goes on.
        if !was_paused {
            self.store
                .write(move |ctx| turns::pause_automation(ctx, chat, false))
                .await?;
        }
        Ok(())
    }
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
        pulse.begin(start);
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
    }
}

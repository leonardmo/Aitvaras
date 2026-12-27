//! Chats go on by themselves after a network outage (chat.md, "After a
//! network outage").

use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

use aitvaras_agents::{AgentKind, FailureKind, TurnOutcome};
use aitvaras_contain::supervised;
use aitvaras_model::{Notification, NotificationKind};
use aitvaras_store::Change;
use aitvaras_store::chats::ChatStatus;
use tokio::time::Instant;

use super::pulse::Stopping;
use super::{ChatService, Session, lock};
use crate::network::{Network, Route};

/// How long the model may say nothing after the network came back or
/// changed.
pub(super) const RECONNECT_AFTER: Duration = Duration::from_secs(20);
/// How often the network is looked at while a turn runs.
const LOOK_EVERY: Duration = Duration::from_secs(2);
/// Tries before the user has to look.
const MAX_TRIES: u32 = 3;
const GAVE_UP: &str =
    "The connection was lost, and three tries to continue didn't work. Open the chat to go on.";
const BACKGROUND: &str = "The connection was lost while a command runs in the background. \
    Continuing would end it. Open the chat to decide.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum News {
    Lost,
    /// The network is back, or another one.
    Changed,
}

/// A turn that ended because of the outage and goes on after it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Held {
    /// The row that opened it.
    pub(super) opened: Option<u64>,
    /// The chat's `stop_revision` then: any more is the user's Stop.
    pub(super) revision: i64,
    pub(super) since: Instant,
}

/// What the network did to a chat. Unlike the rest of the pulse it stays
/// from a turn to the one that continues it.
#[derive(Debug, Default)]
pub(super) struct Outage {
    /// The device is offline since.
    pub(super) offline: Option<Instant>,
    /// The network came back or changed then, and the provider hasn't
    /// answered since.
    pub(super) owed: Option<Instant>,
    /// How often the chat went on by itself without an answer since.
    pub(super) tries: u32,
    pub(super) gave_up: bool,
    /// The turn that begins next is such a try.
    pub(super) ours: bool,
    /// The user stopped the turn, or something else did.
    pub(super) stopped: bool,
    pub(super) held: Option<Held>,
}

/// What is to be done about a chat now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Nothing,
    /// Stop the silent turn and go on.
    Restart,
    /// Go on after the turn that ended.
    GoOn,
    GiveUp,
}

impl Outage {
    /// For a turn that begins now.
    pub(super) fn next_turn(&self, offline: bool, now: Instant) -> Self {
        Outage {
            offline: offline.then_some(now),
            owed: (self.ours && !offline).then_some(now),
            tries: if self.ours { self.tries } else { 0 },
            ..Outage::default()
        }
    }

    pub(super) fn news(&mut self, news: News, now: Instant) {
        match news {
            News::Lost => {
                self.offline = Some(now);
                self.owed = None;
            }
            News::Changed => {
                self.offline = None;
                // After the last try only the user goes on.
                self.owed = (!self.gave_up).then_some(now);
            }
        }
    }

    /// The provider answered: the connection works.
    pub(super) fn answered(&mut self, at: Instant) {
        self.tries = 0;
        self.gave_up = false;
        self.owed = self.owed.filter(|since| *since >= at);
        // Such as through a proxy in the local network.
        self.offline = self.offline.filter(|since| *since >= at);
    }

    /// Whether the outage may be why a turn failed just now.
    pub(super) fn explains(&self, failure: FailureKind) -> bool {
        match failure {
            // After the last try only the user goes on.
            _ if self.gave_up => false,
            // The CLI may not say what kept the provider away.
            FailureKind::Provider => self.offline.is_some(),
            FailureKind::Offline => self.offline.is_some() || self.owed.is_some(),
            _ => false,
        }
    }

    /// `quiet`: the running turn's last sign of life. `None` without one, or
    /// while it waits for something that isn't the agent.
    pub(super) fn step(&self, quiet: Option<Instant>, after: Duration, now: Instant) -> Step {
        if self.offline.is_some() || self.stopped || self.gave_up {
            return Step::Nothing;
        }
        let over = |since: Instant, wait| now.saturating_duration_since(since) >= wait;
        if let Some(held) = self.held {
            let due = match self.owed {
                // Names may not resolve in the first moment.
                Some(back) if self.tries == 0 => over(back.max(held.since), after / 4),
                _ => over(held.since, after * self.tries.max(1)),
            };
            return match due {
                false => Step::Nothing,
                true if self.tries >= MAX_TRIES => Step::GiveUp,
                true => Step::GoOn,
            };
        }
        match (self.owed, quiet) {
            (Some(owed), Some(quiet)) if over(owed.max(quiet), after * (self.tries + 1)) => {
                if self.tries >= MAX_TRIES {
                    Step::GiveUp
                } else {
                    Step::Restart
                }
            }
            _ => Step::Nothing,
        }
    }
}

impl Session {
    /// Whether its agent needs the internet. Pi works with models on the
    /// device or a server of the user's.
    fn needs_network(&self) -> bool {
        self.kind != AgentKind::Pi && !self.launched_local.load(Ordering::SeqCst)
    }

    fn forget_held(&self) -> bool {
        lock(&self.pulse).outage.held = None;
        std::mem::take(&mut lock(&self.live).continues)
    }
}

impl ChatService {
    /// Watches `network` for the chats that run here. Once.
    pub fn watch_network(self: &Arc<Self>, network: Arc<dyn Network>) {
        if self.network.set(network.clone()).is_err() {
            return;
        }
        let service = Arc::downgrade(self);
        self.runtime.spawn(supervised(move || {
            watch(Weak::clone(&service), network.clone())
        }));
    }

    /// How long the model may say nothing after an outage, for tests.
    pub fn set_reconnect_after(&self, after: Duration) {
        self.reconnect_after_ms
            .store(after.as_millis() as u64, Ordering::Relaxed);
    }

    pub(super) fn reconnect_after(&self) -> Duration {
        Duration::from_millis(self.reconnect_after_ms.load(Ordering::Relaxed))
    }

    fn look_at_network(self: &Arc<Self>, sessions: &[Arc<Session>], news: Option<News>) {
        let (now, after) = (Instant::now(), self.reconnect_after());
        for session in sessions {
            let agent = session.agent();
            let (last_sign, last_answer) = agent
                .as_ref()
                .map_or((None, None), |a| (a.last_sign(), a.last_answer()));
            let background = agent.is_some_and(|agent| agent.works_in_background());
            let busy = super::pulse::busy(&lock(&session.live));
            let (step, open) = {
                let mut pulse = lock(&session.pulse);
                pulse.sign(last_sign);
                pulse.answered(last_answer);
                // Also what came back while nobody looked.
                let back = pulse.outage.offline.is_some() && !self.offline.load(Ordering::SeqCst);
                if let Some(news) = news.or(back.then_some(News::Changed)) {
                    pulse.outage.news(news, now);
                }
                let mut step = pulse.reconnect(busy, after, now);
                // The restart ends the process, and that work with it.
                if background && step == Step::Restart {
                    step = Step::GiveUp;
                }
                if step == Step::GiveUp {
                    pulse.give_up();
                }
                let outage = &pulse.outage;
                let open = outage.offline.is_some() || outage.owed.is_some() || outage.gave_up;
                (step, open)
            };
            if open {
                // Its event loop shows what changed.
                session.began.notify_one();
            }
            let (service, session) = (Arc::clone(self), Arc::clone(session));
            match step {
                Step::Nothing => {}
                Step::Restart => {
                    self.runtime
                        .spawn(async move { service.restart(&session).await });
                }
                Step::GoOn => {
                    self.runtime
                        .spawn(async move { service.go_on_after(&session).await });
                }
                Step::GiveUp => {
                    self.release_held(&session);
                    let body = if background { BACKGROUND } else { GAVE_UP };
                    self.runtime
                        .spawn(async move { service.say_gave_up(&session, body).await });
                }
            }
        }
    }

    /// The turn failed, maybe because of the outage: then it goes on after
    /// it. Before the pulse ends with the turn.
    pub(super) fn may_hold(&self, session: &Session, outcome: &TurnOutcome) -> bool {
        let TurnOutcome::Failed(failure) = outcome else {
            return false;
        };
        let Some(network) = self.network.get().filter(|_| session.needs_network()) else {
            return false;
        };
        let agent = session.agent();
        if agent.as_ref().is_some_and(|a| a.works_in_background()) {
            return false;
        }
        let answer = agent.and_then(|agent| agent.last_answer());
        let mut pulse = lock(&session.pulse);
        pulse.answered(answer);
        // The CLI may be faster than the next look.
        if pulse.outage.offline.is_none() && network.route().is_none() {
            pulse.outage.news(News::Lost, Instant::now());
        }
        !pulse.outage.stopped && pulse.outage.explains(*failure)
    }

    pub(super) async fn hold_failed(&self, session: &Session, opened: Option<u64>) {
        let Ok(record) = self.record(session.chat).await else {
            return;
        };
        let holds = record.status == ChatStatus::Failed && {
            let mut pulse = lock(&session.pulse);
            let holds = !pulse.outage.stopped;
            if holds {
                pulse.outage.held = Some(Held {
                    opened,
                    revision: record.stop_revision,
                    since: Instant::now(),
                });
                lock(&session.live).continues = true;
            }
            holds
        };
        if !holds {
            // Our own stop, to go on: what follows it decides.
            if !lock(&session.pulse).outage.ours {
                self.settle_held(session.chat, record.stop_revision).await;
            }
            return;
        }
        self.network_wanted.notify_one();
        self.store.announce(Change::Chat(session.chat));
    }

    /// The chat doesn't go on by itself any more: the user stopped it, a
    /// turn began, or it was tried often enough.
    pub(super) fn release_held(&self, session: &Session) {
        if session.forget_held() {
            self.store.announce(Change::Chat(session.chat));
        }
    }

    /// What "Stop and continue" does, for an agent that lost its connection
    /// without noticing.
    async fn restart(self: &Arc<Self>, session: &Arc<Session>) {
        let Some(done) = Stopping::begin(session) else {
            return;
        };
        let background = session.agent().is_some_and(|a| a.works_in_background());
        {
            let busy = super::pulse::busy(&lock(&session.live));
            let mut pulse = lock(&session.pulse);
            // Something may have come while this waited for its turn.
            let step = pulse.reconnect(busy, self.reconnect_after(), Instant::now());
            if step != Step::Restart || background {
                return;
            }
            pulse.outage.tries += 1;
            pulse.outage.ours = true;
        }
        let _ = self.stop_then_go_on(session, true).await;
        lock(&session.pulse).outage.ours = false;
        drop(done);
        // The user's Stop came first, and the turn that ended in between left
        // its report to us. Nothing waits after a stop of ours.
        if lock(&session.pulse).outage.stopped {
            self.settle_held(session.chat, -1).await;
        }
    }

    async fn go_on_after(self: &Arc<Self>, session: &Arc<Session>) {
        let Some(_done) = Stopping::begin(session) else {
            return;
        };
        let held = {
            let mut pulse = lock(&session.pulse);
            let Some(held) = pulse.outage.held.take() else {
                return;
            };
            pulse.outage.tries += 1;
            pulse.outage.ours = true;
            held
        };
        {
            // The process stays between turns, with its dead connections.
            let _sending = session.sending.lock().await;
            let _launching = session.launching.lock().await;
            let failed = self
                .record(session.chat)
                .await
                .is_ok_and(|r| r.status == ChatStatus::Failed && r.stop_revision == held.revision);
            if self.is_current(session) && failed {
                self.detach(session).await;
            } else {
                lock(&session.pulse).outage.ours = false;
                drop(_sending);
                self.release_held(session);
                self.settle_held(session.chat, held.revision).await;
                return;
            }
        }
        if let Ok(Some(stop)) = self.go_on(session, held.opened, held.revision, true).await {
            self.restate_stop(session, stop, true).await;
            // Its message waits at a handover card, so nothing goes on yet.
            let record = self.record(session.chat).await;
            if let Ok(record) = record
                && self.held_for_handover(&record).await.unwrap_or(false)
            {
                self.settle_held(session.chat, held.revision).await;
            }
        } else {
            self.settle_held(session.chat, held.revision).await;
        }
        lock(&session.pulse).outage.ours = false;
        self.release_held(session);
    }

    async fn say_gave_up(&self, session: &Session, body: &str) {
        self.report_gave_up(session.chat).await;
        let Ok(record) = self.record(session.chat).await else {
            return;
        };
        self.engine.notify(Notification {
            id: format!("stuck-{}", session.chat),
            title: record.title,
            body: body.into(),
            kind: NotificationKind::Notice,
            chat: Some(session.chat),
            silent: false,
        });
    }
}

async fn watch(service: Weak<ChatService>, network: Arc<dyn Network>) {
    // `None`: nobody needed it.
    let mut known: Option<Route> = None;
    loop {
        let Some(running) = service.upgrade() else {
            return;
        };
        let sessions: Vec<_> = lock(&running.sessions)
            .values()
            .filter(|session| session.needs_network() && lock(&session.pulse).needs_network())
            .cloned()
            .collect();
        if sessions.is_empty() {
            known = None;
            running.offline.store(false, Ordering::SeqCst);
            let wanted = Arc::clone(&running.network_wanted);
            drop(running);
            wanted.notified().await;
            continue;
        }
        let route = network.route();
        let news = match known.replace(route) {
            None => route.is_none().then_some(News::Lost),
            Some(old) if old.is_none() => (!route.is_none()).then_some(News::Changed),
            Some(_) if route.is_none() => Some(News::Lost),
            Some(old) => old.lost_in(&route).then_some(News::Changed),
        };
        running.offline.store(route.is_none(), Ordering::SeqCst);
        running.look_at_network(&sessions, news);
        let look = LOOK_EVERY.min(running.reconnect_after() / 10);
        drop((sessions, running));
        tokio::time::sleep(look).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AFTER: Duration = RECONNECT_AFTER;

    #[test]
    fn a_silent_turn_gets_longer_with_each_try_and_then_it_ends() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut outage = Outage::default();
        assert_eq!(outage.step(Some(start), AFTER, at(900)), Step::Nothing);
        outage.news(News::Lost, at(5));
        assert_eq!(outage.step(Some(start), AFTER, at(900)), Step::Nothing);
        outage.news(News::Changed, at(10));
        let step = |outage: &Outage, s| outage.step(Some(at(10)), AFTER, at(s));
        assert_eq!(step(&outage, 29), Step::Nothing);
        assert_eq!(step(&outage, 30), Step::Restart);
        assert_eq!(outage.step(None, AFTER, at(30)), Step::Nothing, "it waits");
        outage.tries = 2;
        assert_eq!(step(&outage, 69), Step::Nothing);
        assert_eq!(step(&outage, 70), Step::Restart);
        outage.tries = 3;
        assert_eq!(step(&outage, 90), Step::GiveUp);
        outage.gave_up = true;
        outage.news(News::Changed, at(100));
        assert_eq!(step(&outage, 900), Step::Nothing, "the user's turn");
        assert!(!outage.explains(FailureKind::Offline), "also when it fails");
        outage.answered(at(901));
        assert_eq!((outage.tries, outage.gave_up), (0, false));
    }

    #[test]
    fn only_an_answer_from_after_the_change_settles_it() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut outage = Outage::default();
        outage.news(News::Changed, at(10));
        outage.answered(at(9));
        assert!(outage.owed.is_some());
        outage.answered(at(11));
        assert!(outage.owed.is_none());
        // A proxy in the local network needs no way out.
        outage.news(News::Lost, at(20));
        outage.answered(at(21));
        assert!(outage.offline.is_none());
    }

    #[test]
    fn a_turn_the_outage_ended_waits_for_the_network() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut outage = Outage::default();
        assert!(!outage.explains(FailureKind::Offline), "no outage here");
        outage.news(News::Lost, at(1));
        assert!(outage.explains(FailureKind::Provider));
        assert!(!outage.explains(FailureKind::SignedOut));
        outage.held = Some(Held {
            opened: None,
            revision: 0,
            since: at(2),
        });
        assert_eq!(outage.step(None, AFTER, at(900)), Step::Nothing);
        outage.news(News::Changed, at(900));
        assert!(!outage.explains(FailureKind::Provider));
        assert_eq!(outage.step(None, AFTER, at(904)), Step::Nothing);
        assert_eq!(outage.step(None, AFTER, at(905)), Step::GoOn);
        outage.tries = 3;
        assert_eq!(outage.step(None, AFTER, at(960)), Step::GiveUp);
    }
}

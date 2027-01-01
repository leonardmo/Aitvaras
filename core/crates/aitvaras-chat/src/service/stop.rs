//! How a Stop ends its turn, whatever the CLI does (chat.md, "Stopped
//! turns").

use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::transcript::Marker;
use aitvaras_agents::{Agent, TurnOutcome};
use aitvaras_model::InvocationId;
use aitvaras_store::Change;
use aitvaras_store::chats::ChatStatus;
use tokio::time::Instant;

use super::pulse::STOP_WAIT;
use super::{ChatError, ChatService, Session, lock};

/// How long a turn whose CLI refused the Stop can still end by itself: the
/// refusal may only mean that it just did, and its last events are on the way.
const LAST_EVENTS: Duration = Duration::from_millis(500);

/// What a Stop is meant for.
pub(super) struct Stopped {
    /// The session's turn count after the Stop.
    pub number: u64,
    /// The turn, by its record. `None` for a chat that is active without
    /// one, such as at a handover card.
    pub turn: Option<InvocationId>,
    /// The agent at work on it. `None` when the turn's message didn't reach
    /// one: an agent that runs then knows nothing of the turn, so no word of
    /// its can end it (#600), and it stays for the next message.
    pub agent: Option<Arc<dyn Agent>>,
}

impl Session {
    /// The turn that runs now, by its record.
    pub(super) async fn open_turn(&self) -> Option<InvocationId> {
        let state = self.state.lock().await;
        state.edit_turn.as_ref().map(|turn| turn.invocation)
    }

    /// Whether the turn's message goes to the agent now. One that was stopped
    /// goes nowhere, and a Stop from here on is the agent's.
    pub(super) fn hand_over(&self, turn: u64) -> bool {
        let mut unsent = lock(&self.unsent);
        let goes = self.is_current(turn);
        if goes {
            *unsent = None;
        }
        goes
    }

    /// Waits until the turn a Stop was meant for has ended.
    async fn ended(&self, stopped: &Stopped) {
        while stopped.turn.is_some() && self.open_turn().await == stopped.turn {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// What a Stop is for that just ended the current turn's claim. Called
    /// with the `sending` lock held.
    pub(super) async fn stopped(&self, number: u64) -> Stopped {
        let state = self.state.lock().await;
        let open = state.edit_turn.as_ref();
        let unsent = lock(&self.unsent).map(|input| input.0.to_string());
        let reached = open.is_none_or(|open| unsent.as_ref() != Some(&open.input));
        Stopped {
            number,
            turn: open.map(|open| open.invocation),
            agent: self.agent().filter(|_| reached),
        }
    }
}

impl ChatService {
    /// Asks the CLI to stop. Its turn ends with the CLI's own word, or here:
    /// at once when no CLI has it, after [`LAST_EVENTS`] when the CLI refuses,
    /// and after [`STOP_WAIT`] when it doesn't answer, or answers and goes on.
    pub(super) async fn interrupt(
        self: &Arc<Self>,
        session: &Arc<Session>,
        stopped: Stopped,
    ) -> Result<(), ChatError> {
        let Some(agent) = &stopped.agent else {
            return self.end_stopped(session, &stopped).await;
        };
        let deadline = Instant::now() + STOP_WAIT;
        match tokio::time::timeout_at(deadline, agent.interrupt()).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => {
                let _ = tokio::time::timeout(LAST_EVENTS, session.ended(&stopped)).await;
                return self.end_stopped(session, &stopped).await;
            }
            Err(_) => return self.end_stopped(session, &stopped).await,
        }
        if stopped.turn.is_some() {
            let (service, session) = (Arc::clone(self), Arc::clone(session));
            self.runtime.spawn(async move {
                tokio::select! {
                    () = service.closing.cancelled() => {}
                    ended = tokio::time::timeout_at(deadline, session.ended(&stopped)) => {
                        if ended.is_err() {
                            let _ = service.end_stopped(&session, &stopped).await;
                        }
                    }
                }
            });
        }
        Ok(())
    }

    /// Ends the turn a Stop was meant for, unless it ended by itself. The
    /// process at work on it goes too.
    async fn end_stopped(
        &self,
        session: &Arc<Session>,
        stopped: &Stopped,
    ) -> Result<(), ChatError> {
        let _sending = session.sending.lock().await;
        // By the record, so a second Stop doesn't put this one off. Without
        // one, the count says whether something else began.
        let same = match stopped.turn {
            Some(_) => session.open_turn().await == stopped.turn,
            None => session.is_current(stopped.number),
        };
        if !same || !self.is_current(session) {
            return Ok(());
        }
        if !self.record(session.chat).await?.status.is_active() {
            return Ok(());
        }
        let outside = session.runs_outside();
        // First the process, so nothing it still says follows the end.
        // It may have begun a turn of its own, which joined this one, after the
        // Stop looked.
        let at_work = match &stopped.agent {
            Some(agent) => Some(Arc::clone(agent)),
            None => session.stopped(stopped.number).await.agent,
        };
        if let (Some(agent), Some(_)) = (at_work, stopped.turn) {
            let runs = || {
                session
                    .agent()
                    .is_some_and(|current| Arc::ptr_eq(&current, &agent))
            };
            // Not when another one starts already: that holds the lock for
            // long.
            if runs() {
                let _launching = session.launching.lock().await;
                if runs() {
                    self.detach(session).await;
                }
            }
        }
        self.end_turn(
            session,
            Some(Marker::Stopped(TurnOutcome::Interrupted)),
            ChatStatus::Stopped,
        )
        .await;
        if outside && !session.runs_outside() {
            // The header said where it ran.
            self.store.announce(Change::Chats);
        }
        // One that stays may still run outside after Full access ended.
        if let Ok(record) = self.record(session.chat).await {
            self.settle_sandbox(session, &record).await;
        }
        Ok(())
    }
}

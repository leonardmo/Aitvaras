//! How a Stop ends its turn, whatever the CLI does (chat.md, "Stopped
//! turns").

use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::transcript::Marker;
use aitvaras_agents::{Agent, InputId, TurnOutcome};
use aitvaras_model::InvocationId;
use aitvaras_store::Change;
use aitvaras_store::chats::ChatStatus;
use tokio::time::Instant;

use super::pulse::STOP_WAIT;
use super::{ChatError, ChatService, Session};

/// What a Stop is meant for.
pub(super) struct Stopped {
    /// The session's turn count after the Stop.
    pub number: u64,
    /// The turn, by its record. `None` for a chat that is active without
    /// one, such as at a handover card.
    pub turn: Option<InvocationId>,
    pub agent: Option<Arc<dyn Agent>>,
}

impl Session {
    /// The turn that runs now, by its record.
    pub(super) async fn open_turn(&self) -> Option<InvocationId> {
        let state = self.state.lock().await;
        state.edit_turn.as_ref().map(|turn| turn.invocation)
    }
}

impl ChatService {
    /// Asks the CLI to stop. Its turn ends with the CLI's own word, or here:
    /// at once when the CLI refuses, and after [`STOP_WAIT`] when it doesn't
    /// answer, or answers and goes on.
    pub(super) async fn interrupt(
        self: &Arc<Self>,
        session: &Arc<Session>,
        stopped: Stopped,
    ) -> Result<(), ChatError> {
        let deadline = Instant::now() + STOP_WAIT;
        let taken = match &stopped.agent {
            Some(agent) => tokio::time::timeout_at(deadline, agent.interrupt())
                .await
                .is_ok_and(|answer| answer.is_ok()),
            None => false,
        };
        if !taken {
            return self.end_stopped(session, &stopped).await;
        }
        if stopped.turn.is_some() {
            let (service, session) = (Arc::clone(self), Arc::clone(session));
            self.runtime.spawn(async move {
                let ended = async {
                    while session.open_turn().await == stopped.turn {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                };
                tokio::select! {
                    () = service.closing.cancelled() => {}
                    ended = tokio::time::timeout_at(deadline, ended) => {
                        if ended.is_err() {
                            let _ = service.end_stopped(&session, &stopped).await;
                        }
                    }
                }
            });
        }
        Ok(())
    }

    /// Ends the turn a Stop was meant for, unless it ended by itself. Its
    /// process goes too: it may still be at work on the turn.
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
        self.end_turn(
            session,
            Some(Marker::Stopped(TurnOutcome::Interrupted)),
            ChatStatus::Stopped,
        )
        .await;
        if let (Some(agent), Some(_)) = (&stopped.agent, stopped.turn) {
            let runs = || {
                session
                    .agent()
                    .is_some_and(|current| Arc::ptr_eq(&current, agent))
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
        if outside && !session.runs_outside() {
            // The header said where it ran.
            self.store.announce(Change::Chats);
        }
        Ok(())
    }

    /// Ends a turn that was stopped before its agent got the message. The
    /// agent knows nothing of the turn, so no word of its ends it, also when
    /// it took the Stop (#600). It can go on with the next message.
    pub(super) async fn end_unsent(&self, session: &Arc<Session>, input: InputId, turn: u64) {
        let _sending = session.sending.lock().await;
        // Still current: it ended with a reason of its own, or the app quits.
        if session.is_current(turn) || !self.is_current(session) {
            return;
        }
        let open = {
            let state = session.state.lock().await;
            let open = state.edit_turn.as_ref();
            open.is_some_and(|open| open.input == input.0.to_string())
        };
        if open {
            self.end_turn(
                session,
                Some(Marker::Stopped(TurnOutcome::Interrupted)),
                ChatStatus::Stopped,
            )
            .await;
        }
    }
}

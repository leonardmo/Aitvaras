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

#[cfg(test)]
mod tests {
    use aitvaras_agents::{AgentEvent, AgentKind, SessionStart};
    use aitvaras_model::ProjectId;
    use aitvaras_policy::{Engine, ToolRegistry};
    use aitvaras_store::{Store, StoreConfig};
    use aitvaras_testkit::agent::FakeAgent;
    use aitvaras_testkit::{ManualClock, RecordingNotifier, SequentialIds};

    use super::super::pulse::Stopping;
    use super::*;
    use crate::{LaunchError, LaunchMode, Launcher};

    /// Its agents start forever, or it is this one.
    #[derive(Debug, Default)]
    struct Starting(tokio::sync::Notify, Option<Arc<FakeAgent>>);

    /// The first step of `shutdown` comes while a turn's facts are read.
    struct Quits(tokio_util::sync::CancellationToken);

    #[async_trait::async_trait]
    impl crate::TurnContext for Quits {
        fn device(&self) -> Option<String> {
            None
        }
        fn facts(&self, _folder: &std::path::Path) -> Option<String> {
            self.0.cancel();
            None
        }
    }

    #[async_trait::async_trait]
    impl Launcher for Starting {
        async fn launch(
            &self,
            _kind: AgentKind,
            _cwd: &std::path::Path,
            _start: SessionStart,
            _mode: LaunchMode,
        ) -> Result<Arc<dyn Agent>, LaunchError> {
            self.0.notify_one();
            match &self.1 {
                Some(agent) => Ok(agent.clone()),
                None => std::future::pending().await,
            }
        }
    }

    fn service(dir: &std::path::Path, launcher: Arc<Starting>) -> Arc<ChatService> {
        let store = Store::open(StoreConfig {
            path: dir.join("t.sqlite"),
            clock: ManualClock::new(),
            ids: SequentialIds::new(),
            readers: 2,
        })
        .unwrap();
        let engine = Engine::new(store.clone(), ToolRegistry::new(), RecordingNotifier::new());
        let workspace = dir.join("workspace");
        ChatService::new(store, engine, launcher, workspace, SequentialIds::new())
    }

    async fn starting(service: &Arc<ChatService>, launcher: &Starting) -> Arc<Session> {
        service.recover().await.unwrap();
        let started = service.start_chat(ProjectId::GENERAL, AgentKind::Claude, "work");
        let chat = started.await.unwrap();
        launcher.0.notified().await;
        lock(&service.sessions)[&chat].clone()
    }

    /// A start that notices the quit before `shutdown` came to its chat is no
    /// failed turn: the chat stays as it is, for the next start to say that
    /// Aitvaras quit.
    #[tokio::test]
    async fn a_start_that_ends_as_the_app_quits_fails_no_turn() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = Arc::new(Starting::default());
        let service = service(dir.path(), launcher.clone());
        let session = starting(&service, &launcher).await;
        let chat = session.chat;
        let before = service.record(chat).await.unwrap();
        assert_eq!(before.status, ChatStatus::Running);

        // The first step of `shutdown`. The start is through with it once it
        // gives up its lock.
        service.closing.cancel();
        drop(session.launching.lock().await);
        let after = service.record(chat).await.unwrap();
        assert_eq!((after.status, after.rows), (before.status, before.rows));
        service.shutdown().await;
        let after = service.record(chat).await.unwrap();
        assert_eq!(after.status, ChatStatus::Running);
    }

    /// An agent that started as the app quit gets no message any more.
    #[tokio::test]
    async fn a_message_isnt_handed_over_as_the_app_quits() {
        let dir = tempfile::tempdir().unwrap();
        let agent = FakeAgent::new();
        let launcher = Arc::new(Starting(Default::default(), Some(agent.clone())));
        let service = service(dir.path(), launcher.clone());
        service.set_context(Arc::new(Quits(service.closing.clone())));
        let session = starting(&service, &launcher).await;
        service.closing.cancelled().await;
        // Time enough for the message to go out.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(agent.sent().is_empty());
        service.shutdown().await;
        let after = service.record(session.chat).await.unwrap();
        assert_eq!(after.status, ChatStatus::Running);
    }

    /// The system may end the agents at the same time as the app.
    #[tokio::test]
    async fn an_agent_that_ends_as_the_app_quits_fails_no_turn() {
        let dir = tempfile::tempdir().unwrap();
        let agent = FakeAgent::new();
        let launcher = Arc::new(Starting(Default::default(), Some(agent.clone())));
        let service = service(dir.path(), launcher.clone());
        let session = starting(&service, &launcher).await;
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while agent.sent().is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
        let events = lock(&session.events).take().unwrap();
        service.closing.cancel();
        agent.emit(AgentEvent::Exited { failure: None });
        events.await.unwrap();
        let after = service.record(session.chat).await.unwrap();
        assert_eq!(after.status, ChatStatus::Running);
        service.shutdown().await;
    }

    /// Two restarts of a chat at once stop each other's turn, and one reports
    /// the other's stop as the end.
    #[tokio::test]
    async fn a_refused_restart_doesnt_free_the_chat_for_another() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = Arc::new(Starting::default());
        let service = service(dir.path(), launcher.clone());
        let session = starting(&service, &launcher).await;
        let first = Stopping::begin(&session);
        assert!(first.is_some());
        for _ in 0..3 {
            assert!(Stopping::begin(&session).is_none());
        }
        drop(first);
        assert!(Stopping::begin(&session).is_some());
        service.shutdown().await;
    }
}

//! Stop, whatever the agent does with it (chat.md, "Stopped turns"), with a
//! scripted agent, the real store and the policy.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

use aitvaras_agents::transcript::{Marker, Row};
use aitvaras_agents::{AgentKind, TurnOutcome};
use aitvaras_chat::{Sibling, TurnContext};
use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::chats::ChatStatus;
use common::{FakeAgent, FakeLauncher, Setup, poll, setup, wait_sent};
use tokio::sync::Semaphore;

async fn start(s: &Setup) -> ChatId {
    s.service
        .start_chat(ProjectId::GENERAL, AgentKind::Claude, "first")
        .await
        .unwrap()
}

async fn running(s: &Setup, fake: &FakeLauncher) -> (ChatId, Arc<FakeAgent>) {
    let chat = start(s).await;
    poll("the agent", || fake.launched() == 1).await;
    let agent = fake.latest();
    wait_sent(&agent, 1).await;
    (chat, agent)
}

async fn wait_status(s: &Setup, chat: ChatId, status: ChatStatus) {
    s.wait_until("the status", |s| {
        (s.chat(chat).status == status).then_some(())
    })
    .await;
}

fn stops(s: &Setup, chat: ChatId) -> usize {
    let stopped = Row::Marker(Marker::Stopped(TurnOutcome::Interrupted));
    s.rows(chat).iter().filter(|row| **row == stopped).count()
}

/// Holds a turn between its agent's start and its message.
#[derive(Debug)]
struct Held {
    gate: Semaphore,
    waits: AtomicBool,
}

#[async_trait::async_trait]
impl TurnContext for Held {
    async fn siblings(&self, _project: ProjectId, _chat: ChatId) -> Vec<Sibling> {
        self.waits.store(true, SeqCst);
        drop(self.gate.acquire().await);
        Vec::new()
    }
    fn device(&self) -> Option<String> {
        None
    }
    fn facts(&self, _folder: &Path) -> Option<String> {
        None
    }
}

/// The agent finishes starting while Stop waits for its answer (#600). It
/// takes the Stop, but never had the message, so nothing it says ends the
/// turn. It stays for the next message.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_before_the_message_went_out_ends_the_turn() {
    for answers in [true, false] {
        let fake = Arc::new(FakeLauncher::default());
        let s = setup(fake.clone()).await;
        let held = Arc::new(Held {
            gate: Semaphore::new(0),
            waits: AtomicBool::new(false),
        });
        s.service.set_context(held.clone());
        let chat = start(&s).await;
        poll("the turn to be held", || held.waits.load(SeqCst)).await;
        let agent = fake.latest();
        // It sends no event for a Stop.
        agent.late_interrupt.store(true, SeqCst);
        agent.holds_interrupt.store(true, SeqCst);
        let service = Arc::clone(&s.service);
        let stop = tokio::spawn(async move { service.stop(chat).await });
        poll("the interrupt", || agent.interrupted.load(SeqCst)).await;
        if answers {
            agent.holds_interrupt.store(false, SeqCst);
            stop.await.unwrap().unwrap();
            held.gate.close();
        } else {
            held.gate.close();
            wait_status(&s, chat, ChatStatus::Stopped).await;
            agent.holds_interrupt.store(false, SeqCst);
            stop.await.unwrap().unwrap();
        }
        wait_status(&s, chat, ChatStatus::Stopped).await;
        assert!(agent.sent().is_empty());
        assert_eq!(stops(&s, chat), 1);

        s.service.send(chat, "second").await.unwrap();
        assert_eq!(wait_sent(&agent, 1).await, ["second"]);
        assert!(!agent.shut_down.load(SeqCst));
        assert_eq!(fake.launched(), 1);
    }
}

/// The turn ends, and with it the process, which may still be at work
/// (#563). The next message starts another.
async fn ends_with_its_process(s: &Setup, fake: &FakeLauncher, chat: ChatId, agent: &FakeAgent) {
    wait_status(s, chat, ChatStatus::Stopped).await;
    poll("the process to end", || agent.shut_down.load(SeqCst)).await;
    assert_eq!(stops(s, chat), 1);
    s.service.send(chat, "second").await.unwrap();
    poll("the next agent", || fake.launched() == 2).await;
    assert_eq!(wait_sent(&fake.latest(), 1).await, ["second"]);
    assert_eq!(agent.sent(), ["first"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_refuses_the_stop_ends() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    agent.refuses_interrupt.store(true, SeqCst);
    s.service.stop(chat).await.unwrap();
    assert_eq!(s.chat(chat).status, ChatStatus::Stopped);
    ends_with_its_process(&s, &fake, chat, &agent).await;
}

/// The CLI is hung: no answer to the interrupt at all (#528).
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_never_answers_the_stop_ends() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    agent.hangs_interrupt.store(true, SeqCst);
    s.service.stop(chat).await.unwrap();
    ends_with_its_process(&s, &fake, chat, &agent).await;
}

/// It says yes and goes on. Pressing Stop again and again doesn't put its
/// end off.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_takes_the_stop_and_goes_on_ends() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    agent.late_interrupt.store(true, SeqCst);
    while s.chat(chat).status.is_active() {
        s.service.stop(chat).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    ends_with_its_process(&s, &fake, chat, &agent).await;
}

/// A Stop that worked ends nothing later: the process stays, and the turn
/// after it is left alone when the Stop's time is up.
#[tokio::test(flavor = "multi_thread")]
async fn the_turn_after_a_stop_is_left_alone() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    s.service.stop(chat).await.unwrap();
    wait_status(&s, chat, ChatStatus::Stopped).await;
    s.service.send(chat, "second").await.unwrap();
    wait_sent(&agent, 2).await;
    // Longer than a Stop waits for its turn to end.
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(s.chat(chat).status, ChatStatus::Running);
    assert!(!agent.shut_down.load(SeqCst));
    assert_eq!((stops(&s, chat), fake.launched()), (1, 1));
}

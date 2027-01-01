//! Stop, whatever the agent does with it (chat.md, "Stopped turns"), with a
//! scripted agent, the real store and the policy.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use aitvaras_agents::transcript::{Marker, Row};
use aitvaras_agents::{AgentEvent, AgentKind, TurnOrigin, TurnOutcome, WakeReason};
use aitvaras_chat::{Sibling, TurnContext};
use aitvaras_model::{ChatId, Mode, ProjectId};
use aitvaras_store::chats::ChatStatus;
use common::{FakeAgent, FakeLauncher, Setup, poll, setup, wait_sent};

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

/// Holds every turn between its agent's start and its message, until it is
/// let go (or for 20 seconds, so a failed test ends).
#[derive(Debug, Default)]
struct Held {
    open: Mutex<bool>,
    opened: Condvar,
    waits: AtomicBool,
}

impl Held {
    fn let_go(&self) {
        *self.open.lock().unwrap() = true;
        self.opened.notify_all();
    }
}

#[async_trait::async_trait]
impl TurnContext for Held {
    async fn siblings(&self, _project: ProjectId, _chat: ChatId) -> Vec<Sibling> {
        Vec::new()
    }
    fn device(&self) -> Option<String> {
        None
    }
    fn facts(&self, _folder: &Path) -> Option<String> {
        self.waits.store(true, SeqCst);
        let open = self.open.lock().unwrap();
        let most = Duration::from_secs(20);
        drop(self.opened.wait_timeout_while(open, most, |open| !*open));
        None
    }
}

/// Holds the turns from here on.
fn hold(s: &Setup) -> Arc<Held> {
    let held = Arc::new(Held::default());
    s.service.set_context(held.clone());
    held
}

/// The agent has just started when Stop comes, and never had the message, so
/// nothing it says could end the turn (#600). It stays for the next message.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_before_the_message_went_out_ends_the_turn() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let held = hold(&s);
    let chat = start(&s).await;
    poll("the turn to be held", || held.waits.load(SeqCst)).await;
    let agent = fake.latest();
    s.service.stop(chat).await.unwrap();
    assert_eq!(s.chat(chat).status, ChatStatus::Stopped);
    held.let_go();

    s.service.send(chat, "second").await.unwrap();
    assert_eq!(wait_sent(&agent, 1).await, ["second"]);
    assert_eq!(stops(&s, chat), 1);
    assert!(!agent.shut_down.load(SeqCst));
    assert_eq!(fake.launched(), 1);
}

/// An idle agent refuses a Stop, as the real ones do. That is no reason to
/// end it, and what it runs in the background, over a message it never got.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_before_the_next_message_went_out_keeps_the_agent() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    agent.end_turn();
    wait_status(&s, chat, ChatStatus::Idle).await;
    agent.refuses_interrupt.store(true, SeqCst);
    let held = hold(&s);
    s.service.send(chat, "second").await.unwrap();
    poll("the turn to be held", || held.waits.load(SeqCst)).await;
    s.service.stop(chat).await.unwrap();
    assert_eq!(s.chat(chat).status, ChatStatus::Stopped);
    held.let_go();

    s.service.send(chat, "third").await.unwrap();
    assert_eq!(wait_sent(&agent, 2).await, ["first", "third"]);
    assert!(!agent.shut_down.load(SeqCst));
    assert_eq!(fake.launched(), 1);
}

/// The agent starts a turn of its own before the message went out, and that
/// joins the chat's turn. Stop is for the agent then.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_before_the_message_reaches_an_agent_at_work() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    agent.end_turn();
    wait_status(&s, chat, ChatStatus::Idle).await;
    let held = hold(&s);
    s.service.send(chat, "second").await.unwrap();
    poll("the turn to be held", || held.waits.load(SeqCst)).await;
    agent.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
    });
    // Handled in order, so the start before it was too.
    agent.emit(AgentEvent::TextDelta {
        item: None,
        text: "at work".into(),
    });
    poll("its text", || {
        s.service.live(chat).streaming.contains("at work")
    })
    .await;
    s.service.stop(chat).await.unwrap();
    assert!(agent.interrupted.load(SeqCst));
    wait_status(&s, chat, ChatStatus::Stopped).await;
    held.let_go();
    s.service.send(chat, "third").await.unwrap();
    assert_eq!(wait_sent(&agent, 2).await, ["first", "third"]);
}

/// The same with both at once: whichever comes first, the agent doesn't work
/// on below the stopped turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_while_the_agent_starts_its_own_turn_reaches_it() {
    for step in 0..40 {
        let fake = Arc::new(FakeLauncher::default());
        let s = setup(fake.clone()).await;
        let (chat, agent) = running(&s, &fake).await;
        agent.end_turn();
        wait_status(&s, chat, ChatStatus::Idle).await;
        let held = hold(&s);
        s.service.send(chat, "second").await.unwrap();
        poll("the turn to be held", || held.waits.load(SeqCst)).await;
        let starts = async {
            tokio::time::sleep(Duration::from_micros(step * 100)).await;
            agent.emit(AgentEvent::TurnStarted {
                origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
            });
        };
        let (stopped, ()) = tokio::join!(s.service.stop(chat), starts);
        stopped.unwrap();
        poll("the Stop to reach it", || {
            agent.interrupted.load(SeqCst) || agent.shut_down.load(SeqCst)
        })
        .await;
        held.let_go();
        assert_eq!(agent.sent(), ["first"]);
    }
}

/// It goes on talking while its time runs out: nothing of it stays below the
/// stopped turn.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_an_ended_agent_says_follows_the_stop() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    agent.refuses_interrupt.store(true, SeqCst);
    let talker = Arc::clone(&agent);
    let talks = tokio::spawn(async move {
        loop {
            talker.emit(AgentEvent::TextDelta {
                item: None,
                text: "x".into(),
            });
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });
    poll("its text", || !s.service.live(chat).streaming.is_empty()).await;
    s.service.stop(chat).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    talks.abort();
    assert_eq!(s.chat(chat).status, ChatStatus::Stopped);
    assert_eq!(s.service.live(chat).streaming, "");
}

/// The same, with an agent outside the sandbox and Full access switched off
/// meanwhile: that one doesn't stay.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_before_the_message_leaves_no_agent_outside_the_sandbox() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, inside) = running(&s, &fake).await;
    inside.end_turn();
    wait_status(&s, chat, ChatStatus::Idle).await;
    s.service.set_mode(chat, Mode::FullAccess).await.unwrap();
    s.service.send(chat, "outside").await.unwrap();
    poll("the agent outside", || fake.launched() == 2).await;
    let outside = fake.latest();
    wait_sent(&outside, 1).await;
    outside.end_turn();
    wait_status(&s, chat, ChatStatus::Idle).await;

    let held = hold(&s);
    s.service.send(chat, "held").await.unwrap();
    poll("the turn to be held", || held.waits.load(SeqCst)).await;
    s.service.set_mode(chat, Mode::Ask).await.unwrap();
    assert!(!outside.shut_down.load(SeqCst));
    s.service.stop(chat).await.unwrap();
    assert!(outside.shut_down.load(SeqCst));
    held.let_go();
    assert_eq!(outside.sent(), ["outside"]);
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

/// The same when the CLI never answered the Stop and its turn ended by
/// itself: the time runs out during the next turn.
#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_stop_leaves_the_next_turn_alone() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    agent.hangs_interrupt.store(true, SeqCst);
    let service = Arc::clone(&s.service);
    let stop = tokio::spawn(async move { service.stop(chat).await });
    poll("the interrupt", || agent.interrupted.load(SeqCst)).await;
    agent.end_turn();
    s.wait_until("the turn's end", |s| {
        (!s.chat(chat).status.is_active()).then_some(())
    })
    .await;
    s.service.send(chat, "second").await.unwrap();
    wait_sent(&agent, 2).await;
    assert!(!stop.is_finished());
    stop.await.unwrap().unwrap();
    assert_eq!(s.chat(chat).status, ChatStatus::Running);
    assert!(!agent.shut_down.load(SeqCst));
}

/// The turn is over for the CLI, which refuses the Stop, and its last events
/// are still on their way.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_as_the_turn_ends_keeps_the_agent() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    agent.refuses_interrupt.store(true, SeqCst);
    let service = Arc::clone(&s.service);
    let stop = tokio::spawn(async move { service.stop(chat).await });
    poll("the interrupt", || agent.interrupted.load(SeqCst)).await;
    agent.end_turn();
    stop.await.unwrap().unwrap();
    assert!(!s.chat(chat).status.is_active());
    assert!(!agent.shut_down.load(SeqCst));
    assert_eq!(stops(&s, chat), 0);
}

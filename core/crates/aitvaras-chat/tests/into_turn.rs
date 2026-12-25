//! Messages into the running turn (chat.md, "A message into the running
//! turn"), with a scripted agent, the real store and the policy.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use aitvaras_agents::transcript::Row;
use aitvaras_agents::{AgentEvent, AgentKind, TurnOutcome};
use aitvaras_chat::{ChatError, SendTiming, Sent};
use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::chats::ChatStatus;
use aitvaras_testkit::agent::turn_ended;
use common::{FakeAgent, FakeLauncher, Setup, poll, setup, wait_sent};
use uuid::Uuid;

/// A chat whose first turn runs, with an agent that takes messages.
async fn running(s: &Setup, fake: &FakeLauncher) -> (ChatId, Arc<FakeAgent>) {
    let chat = s
        .service
        .start_chat(ProjectId::GENERAL, AgentKind::Claude, "first")
        .await
        .unwrap();
    poll("the agent", || fake.launched() == 1).await;
    let agent = fake.latest();
    agent.steers.store(true, Ordering::SeqCst);
    wait_sent(&agent, 1).await;
    (chat, agent)
}

async fn send(s: &Setup, chat: ChatId, text: &str, timing: SendTiming) -> Uuid {
    match s
        .service
        .send_with(chat, text, Vec::new(), timing)
        .await
        .unwrap()
    {
        Sent::Queued(id) => id,
        Sent::Started => panic!("{text:?} started a turn"),
    }
}

fn given(agent: &FakeAgent) -> Vec<String> {
    agent.steered().into_iter().map(|(_, text)| text).collect()
}

async fn wait_given(agent: &FakeAgent, texts: &[&str]) {
    poll("the agent to be given its messages", || {
        given(agent) == texts
    })
    .await;
}

async fn wait_status(s: &Setup, chat: ChatId, status: ChatStatus) {
    s.wait_until("the status", |s| {
        (s.chat(chat).status == status).then_some(())
    })
    .await;
}

fn queued(s: &Setup, chat: ChatId) -> Vec<String> {
    s.queue(chat).into_iter().map(|q| q.text).collect()
}

/// The user's messages, and whether each was read inside a turn.
fn users(s: &Setup, chat: ChatId) -> Vec<(String, bool)> {
    s.rows(chat)
        .into_iter()
        .filter_map(|row| match row {
            Row::User {
                text, into_turn, ..
            } => Some((text, into_turn)),
            _ => None,
        })
        .collect()
}

fn user(text: &str, into_turn: bool) -> (String, bool) {
    (text.to_owned(), into_turn)
}

async fn wait_users(s: &Setup, chat: ChatId, expected: &[(String, bool)]) {
    s.wait_until("the user's rows", |s| {
        (users(s, chat) == expected).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_reaches_the_running_turn_without_stopping_it() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;

    send(&s, chat, "also this", SendTiming::IntoTurn).await;
    wait_given(&agent, &["also this"]).await;
    // Not read yet: it waits in the queue and has no row.
    assert_eq!(queued(&s, chat), ["also this"]);
    assert_eq!(users(&s, chat), [user("first", false)]);

    agent.read_steered();
    wait_users(&s, chat, &[user("first", false), user("also this", true)]).await;
    assert!(queued(&s, chat).is_empty());
    assert!(s.chat(chat).status.is_active(), "the turn goes on");

    agent.end_turn();
    wait_status(&s, chat, ChatStatus::Idle).await;
    assert_eq!(agent.sent(), ["first"], "never sent again as a turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn after_this_turn_waits_behind_what_goes_into_it() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;

    send(&s, chat, "later", SendTiming::AfterTurn).await;
    send(&s, chat, "now", SendTiming::IntoTurn).await;
    wait_given(&agent, &["now"]).await;
    assert_eq!(queued(&s, chat), ["now", "later"]);

    // The turn ends before the agent reads it and the CLI drops it: it is
    // the next message, once.
    agent.steers.store(false, Ordering::SeqCst);
    agent.end_turn();
    wait_sent(&agent, 2).await;
    agent.end_turn();
    wait_sent(&agent, 3).await;
    agent.end_turn();
    wait_status(&s, chat, ChatStatus::Idle).await;
    assert_eq!(agent.sent(), ["first", "now", "later"]);
    assert_eq!(
        users(&s, chat),
        [
            user("first", false),
            user("now", false),
            user("later", false)
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_the_cli_goes_on_with_by_itself_is_not_sent_again() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;

    send(&s, chat, "one", SendTiming::IntoTurn).await;
    send(&s, chat, "two", SendTiming::IntoTurn).await;
    wait_given(&agent, &["one", "two"]).await;
    agent.end_turn_carrying();
    // The turn the CLI starts is the chat's next one, with the first message.
    wait_users(&s, chat, &[user("first", false), user("one", false)]).await;
    s.wait_until("the queue", |s| (queued(s, chat) == ["two"]).then_some(()))
        .await;
    assert!(s.chat(chat).status.is_active());
    agent.read_steered();
    agent.read_steered();
    wait_users(
        &s,
        chat,
        &[user("first", false), user("one", false), user("two", true)],
    )
    .await;
    agent.end_turn();
    wait_status(&s, chat, ChatStatus::Idle).await;
    assert_eq!(agent.sent(), ["first"], "the CLI had both already");
    assert!(queued(&s, chat).is_empty());
    assert_eq!(fake.launched(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_carried_message_that_may_not_start_goes_out_through_a_new_agent() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;

    send(&s, chat, "one", SendTiming::IntoTurn).await;
    wait_given(&agent, &["one"]).await;
    // The next turn needs another launch, so this CLI must not go on.
    s.store
        .write(|ctx| ctx.set_project_instructions(ProjectId::GENERAL, "Be brief."))
        .await
        .unwrap();
    agent.end_turn_carrying();
    poll("the new agent", || fake.launched() == 2).await;
    let next = fake.latest();
    wait_sent(&next, 1).await;
    assert_eq!(next.sent(), ["one"]);
    assert_eq!(agent.sent(), ["first"]);
    assert_eq!(users(&s, chat), [user("first", false), user("one", false)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_keeps_the_message_and_no_agent_goes_on_with_it() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;

    send(&s, chat, "later", SendTiming::AfterTurn).await;
    send(&s, chat, "now", SendTiming::IntoTurn).await;
    wait_given(&agent, &["now"]).await;
    // The CLI doesn't give it back, and says it goes on with it.
    agent.late_interrupt.store(true, Ordering::SeqCst);
    let service = Arc::clone(&s.service);
    let stopping = tokio::spawn(async move { service.stop(chat).await });
    poll("the stop", || agent.interrupted.load(Ordering::SeqCst)).await;
    let inputs = agent.steered().into_iter().map(|(id, _)| id).collect();
    agent.emit(AgentEvent::InputsCarried { inputs });
    agent.emit(turn_ended(TurnOutcome::Interrupted));
    stopping.await.unwrap().unwrap();
    wait_status(&s, chat, ChatStatus::Stopped).await;
    s.wait_until("the queue to leave the turn", |s| {
        s.queue(chat).iter().all(|q| !q.into_turn).then_some(())
    })
    .await;
    assert_eq!(queued(&s, chat), ["now", "later"], "in the same order");
    assert_eq!(users(&s, chat), [user("first", false)]);
    poll("the agent to end", || {
        agent.shut_down.load(Ordering::SeqCst)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_turn_and_a_crash_keep_the_message() {
    for crash in [false, true] {
        let fake = Arc::new(FakeLauncher::default());
        let s = setup(fake.clone()).await;
        let (chat, agent) = running(&s, &fake).await;
        send(&s, chat, "now", SendTiming::IntoTurn).await;
        wait_given(&agent, &["now"]).await;
        if crash {
            agent.emit(AgentEvent::Exited { failure: None });
        } else {
            agent.emit(turn_ended(TurnOutcome::Failed(
                aitvaras_agents::FailureKind::Provider,
            )));
        }
        s.wait_until("the turn to end", |s| {
            (!s.chat(chat).status.is_active()).then_some(())
        })
        .await;
        assert_eq!(queued(&s, chat), ["now"]);
        assert_eq!(users(&s, chat), [user("first", false)]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_keeps_the_message_and_sends_nothing() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    send(&s, chat, "now", SendTiming::IntoTurn).await;
    wait_given(&agent, &["now"]).await;

    let s = s.restart(fake.clone()).await;
    wait_status(&s, chat, ChatStatus::Stopped).await;
    let queue = s.queue(chat);
    assert_eq!(queue.len(), 1);
    assert!(!queue[0].into_turn, "it goes into no later turn by itself");
    assert_eq!(users(&s, chat), [user("first", false)]);
    assert_eq!(fake.launched(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_takes_none_yet_gets_it_at_its_next_step() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    agent.steers.store(false, Ordering::SeqCst);
    send(&s, chat, "now", SendTiming::IntoTurn).await;
    assert!(given(&agent).is_empty());

    agent.steers.store(true, Ordering::SeqCst);
    agent.emit(AgentEvent::ToolFinished {
        call: "none".into(),
        status: aitvaras_agents::ToolStatus::Succeeded,
        output: "".into(),
    });
    wait_given(&agent, &["now"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_waits_for_a_turn_of_its_own() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, _agent) = running(&s, &fake).await;
    send(&s, chat, "/review", SendTiming::IntoTurn).await;
    assert!(!s.queue(chat)[0].into_turn);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_message_can_be_changed_only_until_the_agent_has_it() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    let id = send(&s, chat, "typo", SendTiming::IntoTurn).await;
    wait_given(&agent, &["typo"]).await;

    // An agent that gives nothing back: neither an edit nor a delete.
    assert!(matches!(
        s.service.hold_queued(chat, id).await,
        Err(ChatError::Invalid(_))
    ));
    assert!(s.service.delete_queued(chat, id).await.is_err());
    assert_eq!(queued(&s, chat), ["typo"]);

    agent.gives_back.store(true, Ordering::SeqCst);
    s.service.hold_queued(chat, id).await.unwrap();
    assert!(given(&agent).is_empty());
    s.service.save_queued(chat, id, "fixed").await.unwrap();
    wait_given(&agent, &["fixed"]).await;
    s.service.delete_queued(chat, id).await.unwrap();
    assert!(given(&agent).is_empty());
    assert!(queued(&s, chat).is_empty());
    agent.end_turn();
    wait_status(&s, chat, ChatStatus::Idle).await;
    assert_eq!(agent.sent(), ["first"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_delivery_goes_in_once() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    let id = Uuid::from_u128(7);
    for _ in 0..2 {
        s.service.deliver(chat, id, "from the phone").await.unwrap();
    }
    wait_given(&agent, &["from the phone"]).await;
    agent.read_steered();
    wait_users(
        &s,
        chat,
        &[user("first", false), user("from the phone", true)],
    )
    .await;
    s.service.deliver(chat, id, "from the phone").await.unwrap();
    assert!(queued(&s, chat).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_and_send_makes_it_the_next_message() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    let id = send(&s, chat, "the other way", SendTiming::IntoTurn).await;
    wait_given(&agent, &["the other way"]).await;
    s.service.send_queued_now(chat, id).await.unwrap();
    s.wait_until("the message", |s| {
        (users(s, chat) == [user("first", false), user("the other way", false)]).then_some(())
    })
    .await;
    assert!(queued(&s, chat).is_empty());
}

/// "Stop and send" from the composer, ahead of what waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_message_can_stop_the_turn() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    send(&s, chat, "later", SendTiming::AfterTurn).await;
    send(&s, chat, "the other way", SendTiming::StopTurn).await;
    s.wait_until("the message", |s| {
        (users(s, chat) == [user("first", false), user("the other way", false)]).then_some(())
    })
    .await;
    assert!(given(&agent).is_empty(), "never part of the stopped turn");
    assert_eq!(queued(&s, chat), ["later"]);
}

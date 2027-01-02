//! Messages into the running turn (chat.md, "A message into the running
//! turn"), with a scripted agent, the real store and the policy.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use aitvaras_agents::transcript::{Marker, Row};
use aitvaras_agents::{AgentEvent, AgentKind, InputId, ModelInfo, TurnOutcome};
use aitvaras_chat::{ChatError, SendTiming, Sent};
use aitvaras_model::{ChatId, Mode, ProjectId};
use aitvaras_store::chats::ChatStatus;
use aitvaras_testkit::agent::turn_ended;
use common::{FakeAgent, FakeLauncher, GatedLauncher, Setup, poll, setup, wait_sent};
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

async fn in_between(s: &Setup, chat: ChatId, id: Uuid) -> Result<(), ChatError> {
    s.service.send_queued_into_turn(chat, id).await
}

/// "Send in between": until the click the agent has nothing, and then only
/// what was clicked, in the order of the clicks.
#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_message_goes_in_between_with_one_click() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    let mut ids = Vec::new();
    for text in ["one", "two", "three"] {
        ids.push(send(&s, chat, text, SendTiming::AfterTurn).await);
    }
    assert!(given(&agent).is_empty());
    in_between(&s, chat, ids[2]).await.unwrap();
    wait_given(&agent, &["three"]).await;
    in_between(&s, chat, ids[0]).await.unwrap();
    wait_given(&agent, &["three", "one"]).await;
    assert_eq!(queued(&s, chat), ["three", "one", "two"]);
    // A second click changes nothing.
    in_between(&s, chat, ids[2]).await.unwrap();

    agent.read_steered();
    agent.read_steered();
    wait_users(
        &s,
        chat,
        &[user("first", false), user("three", true), user("one", true)],
    )
    .await;
    assert_eq!(queued(&s, chat), ["two"]);
    // Read by now: nothing is left to do.
    in_between(&s, chat, ids[2]).await.unwrap();
    agent.end_turn();
    wait_sent(&agent, 2).await;
    assert_eq!(agent.sent(), ["first", "two"]);
}

/// What the running turn can't take keeps waiting, and the click says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_that_doesnt_fit_the_turn_is_refused_in_between() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    let command = send(&s, chat, "/review", SendTiming::AfterTurn).await;
    let edited = send(&s, chat, "edited", SendTiming::AfterTurn).await;
    s.service.hold_queued(chat, edited).await.unwrap();
    for id in [command, edited] {
        let refused = in_between(&s, chat, id).await;
        assert!(matches!(refused, Err(ChatError::Invalid(_))), "{refused:?}");
    }
    assert!(given(&agent).is_empty());
    assert_eq!(queued(&s, chat), ["/review", "edited"]);
}

/// The turn stopped before the click arrived: the message stays paused, and
/// the next turn doesn't get it in between.
#[tokio::test(flavor = "multi_thread")]
async fn a_click_after_the_turn_puts_nothing_into_a_later_one() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    let id = send(&s, chat, "waits", SendTiming::AfterTurn).await;
    s.service.stop(chat).await.unwrap();
    wait_status(&s, chat, ChatStatus::Stopped).await;
    in_between(&s, chat, id).await.unwrap();
    let queue = s.service.queue(chat).await.unwrap();
    assert!(queue.iter().all(|message| !message.into_turn));
    assert_eq!(queued(&s, chat), ["waits"]);
    assert!(given(&agent).is_empty());
    assert_eq!(agent.sent(), ["first"]);
}

/// A Stop is on its way when the click arrives: it stays in force, and the
/// turn being stopped gets nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_click_during_a_stop_doesnt_undo_it() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    let id = send(&s, chat, "waits", SendTiming::AfterTurn).await;
    agent.late_interrupt.store(true, Ordering::SeqCst);
    let service = Arc::clone(&s.service);
    let stopping = tokio::spawn(async move { service.stop(chat).await });
    poll("the stop", || agent.interrupted.load(Ordering::SeqCst)).await;
    assert!(s.chat(chat).status.is_active(), "still stopping");
    in_between(&s, chat, id).await.unwrap();
    assert!(s.chat(chat).automation_paused);
    assert!(s.queue(chat).iter().all(|message| !message.into_turn));
    agent.emit(turn_ended(TurnOutcome::Interrupted));
    stopping.await.unwrap().unwrap();
    wait_status(&s, chat, ChatStatus::Stopped).await;
    assert!(s.chat(chat).automation_paused);
    assert!(given(&agent).is_empty());
    assert_eq!(queued(&s, chat), ["waits"]);
}

/// Continue starts a turn while the queue stays paused. A click there is the
/// user's word: the agent gets the message, and the chat goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_click_in_a_continued_turn_lifts_the_pause() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, _) = running(&s, &fake).await;
    let id = send(&s, chat, "waits", SendTiming::AfterTurn).await;
    s.service.stop(chat).await.unwrap();
    wait_status(&s, chat, ChatStatus::Stopped).await;
    let seq = s.chat(chat).rows;
    s.service.continue_turn(chat, seq).await.unwrap();
    wait_status(&s, chat, ChatStatus::Running).await;
    assert!(s.chat(chat).automation_paused);
    in_between(&s, chat, id).await.unwrap();
    let agent = fake.latest();
    wait_given(&agent, &["waits"]).await;
    assert!(!s.chat(chat).automation_paused);
}

/// The agent starts a turn of its own in a failed or interrupted chat, whose
/// queue is paused. What the user sends or clicks then goes out all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_in_the_agents_own_turn_resumes_the_queue() {
    use aitvaras_agents::{FailureKind, TurnOrigin, WakeReason};
    for outcome in [
        TurnOutcome::Failed(FailureKind::Provider),
        TurnOutcome::Interrupted,
    ] {
        for clicked in [false, true] {
            let fake = Arc::new(FakeLauncher::default());
            let s = setup(fake.clone()).await;
            let (chat, agent) = running(&s, &fake).await;
            let old = send(&s, chat, "old", SendTiming::AfterTurn).await;
            agent.emit(turn_ended(outcome.clone()));
            let paused = |s: &Setup| {
                s.store
                    .read(|c| aitvaras_store::turns::queue_paused(c, chat))
                    .unwrap()
            };
            s.wait_until("the end", |s| {
                (!s.chat(chat).status.is_active()).then_some(())
            })
            .await;
            agent.emit(AgentEvent::TurnStarted {
                origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
            });
            wait_status(&s, chat, ChatStatus::Running).await;
            s.wait_until("the pause", |s| paused(s).then_some(())).await;
            if clicked {
                // Given, and not read before the turn ends.
                in_between(&s, chat, old).await.unwrap();
                wait_given(&agent, &["old"]).await;
            } else {
                send(&s, chat, "please", SendTiming::AfterTurn).await;
            }
            assert!(!paused(&s));
            agent.end_turn();
            wait_sent(&agent, 2).await;
            assert_eq!(agent.sent()[1], "old");
        }
    }
}

/// The agent asks while a message waits: the card stays open, and neither
/// the message nor its click answers it.
#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_message_never_answers_the_agent() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    agent.request("r1", "Bash");
    s.wait_until("the card", |s| {
        (s.service.live(chat).open_requests.len() == 1).then_some(())
    })
    .await;
    let id = send(&s, chat, "yes, do it", SendTiming::AfterTurn).await;
    assert!(given(&agent).is_empty());
    in_between(&s, chat, id).await.unwrap();
    wait_given(&agent, &["yes, do it"]).await;
    assert_eq!(s.service.live(chat).open_requests.len(), 1);
    assert!(agent.answers().is_empty());
}

/// Each message is sent close to the moment the agent reads another one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_being_read_is_never_given_again() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    let mut read = Vec::new();
    for n in 0..60_u64 {
        let (x, y) = (format!("x{n}"), format!("y{n}"));
        send(&s, chat, &x, SendTiming::IntoTurn).await;
        wait_given(&agent, &[&x]).await;
        let service = Arc::clone(&s.service);
        let text = y.clone();
        let other = tokio::spawn(async move {
            let sent = service.send_with(chat, &text, Vec::new(), SendTiming::IntoTurn);
            sent.await.unwrap();
        });
        // The read moves through the other message's sending.
        tokio::time::sleep(std::time::Duration::from_micros((n % 40) * 50)).await;
        agent.read_steered();
        read.push(x);
        other.await.unwrap();
        poll("the other message", || given(&agent).contains(&y)).await;
        while let Some(text) = given(&agent).first().cloned() {
            agent.read_steered();
            read.push(text);
        }
        s.wait_until("the queue", |s| queued(s, chat).is_empty().then_some(()))
            .await;
    }
    let sent: Vec<String> = (0..60)
        .flat_map(|n| [format!("x{n}"), format!("y{n}")])
        .collect();
    assert_eq!(read, sent, "each once, in order");
    let rows: Vec<String> = users(&s, chat).into_iter().map(|(text, _)| text).collect();
    assert_eq!(rows[1..], sent);
}

/// A command needs a turn of its own, also when a message for the running
/// turn became one by an edit (#722): it goes out next, ahead of what waited.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_edited_into_a_command_waits_for_its_own_turn() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    agent.gives_back.store(true, Ordering::SeqCst);
    send(&s, chat, "after", SendTiming::AfterTurn).await;
    let id = send(&s, chat, "look at it", SendTiming::IntoTurn).await;
    send(&s, chat, "and this", SendTiming::IntoTurn).await;
    wait_given(&agent, &["look at it", "and this"]).await;
    s.service.hold_queued(chat, id).await.unwrap();
    s.service.save_queued(chat, id, " /review").await.unwrap();
    wait_given(&agent, &["and this"]).await;
    assert_eq!(queued(&s, chat), ["and this", "/review", "after"]);
    let marks: Vec<bool> = s.queue(chat).iter().map(|q| q.into_turn).collect();
    assert_eq!(marks, [true, false, false]);
    agent.read_steered();
    agent.end_turn();
    let sent = wait_sent(&agent, 2).await;
    assert_eq!(sent[1], "/review");
    assert_eq!(queued(&s, chat), ["after"]);
}

/// The edit began and the agent got the message since, such as when the
/// app's hold ran out: the edit fails instead of disappearing.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_of_a_message_the_agent_has_is_refused() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    let id = send(&s, chat, "typo", SendTiming::IntoTurn).await;
    wait_given(&agent, &["typo"]).await;
    assert!(matches!(
        s.service.save_queued(chat, id, "fixed").await,
        Err(ChatError::Invalid(_))
    ));
    assert_eq!(queued(&s, chat), ["typo"]);

    // One that gives it back gets the new text.
    agent.gives_back.store(true, Ordering::SeqCst);
    s.service.save_queued(chat, id, "fixed").await.unwrap();
    wait_given(&agent, &["fixed"]).await;
}

fn model(id: &str, default: bool) -> ModelInfo {
    ModelInfo {
        id: id.into(),
        aliases: Vec::new(),
        name: id.into(),
        description: String::new(),
        efforts: Vec::new(),
        default_effort: None,
        default,
        more: false,
    }
}

/// The user picked another model during the turn: what they send next is for
/// that one, and the running one never sees it.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_for_another_model_waits_for_it() {
    let fake = Arc::new(FakeLauncher::default());
    *fake.models.lock().unwrap() = vec![model("big", true), model("small", false)];
    *fake.version.lock().unwrap() = Some("1".into());
    let s = setup(fake.clone()).await;
    let refresh = s.service.refresh_models(AgentKind::Claude, false);
    refresh.await.unwrap();
    let (chat, agent) = running(&s, &fake).await;
    assert!(s.service.takes_messages(&s.chat(chat)));
    s.service.set_model(chat, "small", "").await.unwrap();
    assert!(!s.service.takes_messages(&s.chat(chat)));
    send(&s, chat, "private", SendTiming::IntoTurn).await;
    assert!(!s.queue(chat)[0].into_turn);
    agent.end_turn();
    poll("the new agent", || fake.launched() == 2).await;
    wait_sent(&fake.latest(), 1).await;
    assert_eq!(fake.latest().sent(), ["private"]);
    assert!(given(&agent).is_empty());
}

/// The same after Full access ended: the turn still runs outside the sandbox.
/// The other way round the message goes in.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_after_full_access_waits_for_the_sandbox() {
    after_full_access(false).await;
}

/// Its hour ran out a moment ago, and nothing has stored that yet.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_after_full_access_ran_out_waits_for_the_sandbox() {
    after_full_access(true).await;
}

async fn after_full_access(ran_out: bool) {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, first) = running(&s, &fake).await;
    s.service.set_full_access(chat, !ran_out).await.unwrap();
    assert!(s.service.takes_messages(&s.chat(chat)), "a stricter turn");
    first.end_turn();
    wait_status(&s, chat, ChatStatus::Idle).await;

    s.service.send(chat, "outside").await.unwrap();
    poll("the agent", || fake.launched() == 2).await;
    let outside = fake.latest();
    outside.steers.store(true, Ordering::SeqCst);
    wait_sent(&outside, 1).await;
    assert!(s.service.takes_messages(&s.chat(chat)), "the same process");
    if ran_out {
        s.clock.advance_ms(61 * 60_000);
    } else {
        s.service.set_mode(chat, Mode::Ask).await.unwrap();
    }
    send(&s, chat, "inside", SendTiming::IntoTurn).await;
    assert!(!s.queue(chat)[0].into_turn);
    outside.end_turn();
    poll("the next agent", || fake.launched() == 3).await;
    wait_sent(&fake.latest(), 1).await;
    assert_eq!(fake.latest().sent(), ["inside"]);
    assert!(given(&outside).is_empty());
}

/// Paused while the CLI is about to go on with a message by itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_paused_chat_starts_nothing_with_a_carried_message() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    send(&s, chat, "one", SendTiming::IntoTurn).await;
    wait_given(&agent, &["one"]).await;
    s.store
        .write(move |ctx| aitvaras_store::turns::pause_automation(ctx, chat, true))
        .await
        .unwrap();
    agent.end_turn_carrying();
    poll("the agent to end", || {
        agent.shut_down.load(Ordering::SeqCst)
    })
    .await;
    assert_eq!(queued(&s, chat), ["one"]);
    assert_eq!(users(&s, chat), [user("first", false)]);
    assert!(s.chat(chat).automation_paused);
}

/// The app ends the turn itself: the agent still has the message and could go
/// on with it, so it ends too.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_refuses_the_stop_ends_with_the_message_it_has() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    send(&s, chat, "now", SendTiming::IntoTurn).await;
    wait_given(&agent, &["now"]).await;
    agent.refuses_interrupt.store(true, Ordering::SeqCst);
    s.service.stop(chat).await.unwrap();
    wait_status(&s, chat, ChatStatus::Stopped).await;
    assert!(agent.shut_down.load(Ordering::SeqCst));
    assert_eq!(queued(&s, chat), ["now"]);
}

/// Edited, a message goes to the end of what the CLI has. It goes on with the
/// other one first, and isn't ended for that.
#[tokio::test(flavor = "multi_thread")]
async fn the_cli_goes_on_in_its_own_order_after_an_edit() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    agent.gives_back.store(true, Ordering::SeqCst);
    let a = send(&s, chat, "a", SendTiming::IntoTurn).await;
    send(&s, chat, "b", SendTiming::IntoTurn).await;
    wait_given(&agent, &["a", "b"]).await;
    s.service.hold_queued(chat, a).await.unwrap();
    s.service.save_queued(chat, a, "a2").await.unwrap();
    wait_given(&agent, &["b", "a2"]).await;
    agent.end_turn_carrying();
    wait_users(&s, chat, &[user("first", false), user("b", false)]).await;
    assert_eq!(queued(&s, chat), ["a2"]);
    assert!(!agent.shut_down.load(Ordering::SeqCst));
    assert_eq!(fake.launched(), 1);
}

/// Picked between two turns: a follow-up sent while the new model starts is
/// for that one, so it goes into its turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_follow_up_while_another_model_starts_goes_into_its_turn() {
    while_another_model_starts(false).await;
}

/// The same after the CLI ended by itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_follow_up_while_another_model_starts_after_a_crash_goes_into_its_turn() {
    while_another_model_starts(true).await;
}

async fn while_another_model_starts(crashed: bool) {
    let gate = GatedLauncher::new();
    let fake = &gate.inner;
    *fake.models.lock().unwrap() = vec![model("big", true), model("small", false)];
    *fake.version.lock().unwrap() = Some("1".into());
    let s = setup(gate.clone()).await;
    let refresh = s.service.refresh_models(AgentKind::Claude, false);
    refresh.await.unwrap();
    gate.allow(1);
    let (chat, first) = running(&s, fake).await;
    if crashed {
        first.emit(AgentEvent::Exited { failure: None });
        wait_status(&s, chat, ChatStatus::Failed).await;
    } else {
        first.end_turn();
        wait_status(&s, chat, ChatStatus::Idle).await;
    }
    s.service.set_model(chat, "small", "").await.unwrap();
    let service = Arc::clone(&s.service);
    let second = tokio::spawn(async move { service.send(chat, "second").await });
    poll("the launch", || gate.waiting.load(Ordering::SeqCst) == 2).await;
    send(&s, chat, "and this", SendTiming::IntoTurn).await;
    assert!(s.queue(chat)[0].into_turn);
    gate.allow(1);
    poll("the new agent", || fake.launched() == 2).await;
    let agent = fake.latest();
    agent.steers.store(true, Ordering::SeqCst);
    wait_sent(&agent, 1).await;
    second.await.unwrap().unwrap();
    // Whatever the turn does next tries again.
    agent.emit(AgentEvent::ToolFinished {
        call: "call".into(),
        status: aitvaras_agents::ToolStatus::Succeeded,
        output: serde_json::Value::Null,
    });
    wait_given(&agent, &["and this"]).await;
}

/// Claude Code drops a message whose ID it has seen, also after giving it
/// back. So one that was edited, or whose edit was cancelled, goes in anew.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_given_back_goes_in_under_a_new_id() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    agent.gives_back.store(true, Ordering::SeqCst);
    let id = send(&s, chat, "typo", SendTiming::IntoTurn).await;
    wait_given(&agent, &["typo"]).await;
    s.service.hold_queued(chat, id).await.unwrap();
    assert!(given(&agent).is_empty());
    s.service.save_queued(chat, id, "fixed").await.unwrap();
    wait_given(&agent, &["fixed"]).await;
    s.service.hold_queued(chat, id).await.unwrap();
    s.service.release_queued(chat, id).await.unwrap();
    wait_given(&agent, &["fixed"]).await;
    assert_eq!(queued(&s, chat), ["fixed"], "not read yet");
    agent.read_steered();
    wait_users(&s, chat, &[user("first", false), user("fixed", true)]).await;
    assert!(s.queue(chat).is_empty());
}

fn tool_finished(agent: &FakeAgent) {
    agent.emit(AgentEvent::ToolFinished {
        call: "call".into(),
        status: aitvaras_agents::ToolStatus::Succeeded,
        output: serde_json::Value::Null,
    });
}

/// Something in Aitvaras breaks (#576) while the agent has a message: the
/// message waits like after any failure, and the next agent gets it once.
#[tokio::test(flavor = "multi_thread")]
async fn a_broken_session_neither_loses_nor_repeats_a_message() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    // One it hasn't read, and one whose confirmation breaks.
    for confirmed in [false, true] {
        let launched = fake.launched();
        let chat = s
            .service
            .start_chat(ProjectId::GENERAL, AgentKind::Claude, "first")
            .await
            .unwrap();
        poll("the agent", || fake.launched() == launched + 1).await;
        let broken = fake.latest();
        broken.steers.store(true, Ordering::SeqCst);
        wait_sent(&broken, 1).await;
        send(&s, chat, "also this", SendTiming::IntoTurn).await;
        wait_given(&broken, &["also this"]).await;

        *broken.panics_in.lock().unwrap() = Some("next_event");
        if confirmed {
            broken.read_steered();
        } else {
            tool_finished(&broken);
        }
        wait_status(&s, chat, ChatStatus::Failed).await;
        assert!(broken.shut_down.load(Ordering::SeqCst));
        assert_eq!(queued(&s, chat), ["also this"], "it waits");
        assert_eq!(users(&s, chat), [user("first", false)]);

        s.service.send(chat, "go on").await.unwrap();
        poll("the new agent", || fake.launched() == launched + 2).await;
        let agent = fake.latest();
        agent.steers.store(true, Ordering::SeqCst);
        wait_sent(&agent, 1).await;
        tool_finished(&agent);
        agent.end_turn();
        wait_sent(&agent, 2).await;
        agent.end_turn();
        wait_status(&s, chat, ChatStatus::Idle).await;
        assert!(s.queue(chat).is_empty());
        assert!(given(&agent).is_empty(), "not into a turn as well");
        assert_eq!(agent.sent(), ["go on", "also this"]);
        let all = ["first", "go on", "also this"].map(|text| user(text, false));
        assert_eq!(users(&s, chat), all);
    }
}

/// The CLI goes on with a message while Full access runs out: another
/// process gets it, under an ID that one's session hasn't seen.
#[tokio::test(flavor = "multi_thread")]
async fn a_carried_message_for_a_new_process_gets_a_new_id() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, first) = running(&s, &fake).await;
    s.service.set_full_access(chat, false).await.unwrap();
    first.end_turn();
    wait_status(&s, chat, ChatStatus::Idle).await;
    s.service.send(chat, "outside").await.unwrap();
    poll("the agent", || fake.launched() == 2).await;
    let outside = fake.latest();
    outside.steers.store(true, Ordering::SeqCst);
    wait_sent(&outside, 1).await;
    send(&s, chat, "on", SendTiming::IntoTurn).await;
    wait_given(&outside, &["on"]).await;
    let seen = outside.steered()[0].0;
    s.clock.advance_ms(61 * 60_000);
    outside.end_turn_carrying();
    poll("the next agent", || fake.launched() == 3).await;
    let inside = fake.latest();
    wait_sent(&inside, 1).await;
    assert_eq!(inside.sent(), ["on"]);
    assert!(!inside.inputs().contains(&seen), "the same ID again");
    assert_eq!(
        users(&s, chat),
        [
            user("first", false),
            user("outside", false),
            user("on", false)
        ]
    );
}

/// The CLI gives a message back after its turn began: the turn ends stopped,
/// so the user can send it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_carried_message_given_back_can_be_sent_again() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    send(&s, chat, "on", SendTiming::IntoTurn).await;
    wait_given(&agent, &["on"]).await;
    let inputs = vec![agent.steered()[0].0];
    agent.end_turn_carrying();
    wait_users(&s, chat, &[user("first", false), user("on", false)]).await;
    agent.emit(AgentEvent::TurnUnread { inputs });
    wait_status(&s, chat, ChatStatus::Stopped).await;
    let stopped = Row::Marker(Marker::Stopped(TurnOutcome::Interrupted));
    assert!(s.rows(chat).contains(&stopped), "{:?}", s.rows(chat));
}

/// The same for a message that was taken back before: the turn that runs by
/// then is another one, and goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_given_back_ends_no_other_turn() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake).await;
    send(&s, chat, "later", SendTiming::AfterTurn).await;
    agent.end_turn();
    agent.emit(AgentEvent::TurnUnread {
        inputs: vec![InputId(Uuid::from_u128(77))],
    });
    wait_sent(&agent, 2).await;
    agent.emit(AgentEvent::TurnUnread {
        inputs: vec![InputId(Uuid::from_u128(78))],
    });
    agent.emit(AgentEvent::ToolStarted {
        call: "c1".into(),
        name: "Read".into(),
        input: serde_json::json!({ "file_path": "working" }),
    });
    s.wait_until("the answer", |s| {
        format!("{:?}", s.rows(chat))
            .contains("working")
            .then_some(())
    })
    .await;
    assert!(s.chat(chat).status.is_active());
}

/// Quitting while an agent still starts ends the start, and no process of it
/// is left.
#[tokio::test(flavor = "multi_thread")]
async fn quitting_ends_an_agent_that_still_starts() {
    let gate = GatedLauncher::new();
    let s = setup(gate.clone()).await;
    s.service
        .start_chat(ProjectId::GENERAL, AgentKind::Claude, "first")
        .await
        .unwrap();
    poll("the launch", || gate.waiting.load(Ordering::SeqCst) == 1).await;
    let quit = tokio::time::timeout(std::time::Duration::from_secs(10), s.service.shutdown());
    quit.await.expect("it waits for the slow start");
    gate.open();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(gate.inner.launched(), 0, "the start went on");
}

/// While an agent starts outside the sandbox, the chat already says so, also
/// once the user picked Pi, which stays inside, for the next turn.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_still_starts_shows_where_it_will_run() {
    let gate = GatedLauncher::new();
    let s = setup(gate.clone()).await;
    gate.allow(1);
    let (chat, first) = running(&s, &gate.inner).await;
    first.end_turn();
    wait_status(&s, chat, ChatStatus::Idle).await;
    (s.service
        .set_mode(chat, aitvaras_model::Mode::FullAccess)
        .await)
        .unwrap();
    let service = Arc::clone(&s.service);
    let sending = tokio::spawn(async move { service.send(chat, "outside").await });
    poll("the launch", || gate.waiting.load(Ordering::SeqCst) == 2).await;
    assert_eq!(s.service.sandbox(&s.chat(chat)), (false, None));
    (s.service.set_agent(chat, AgentKind::Pi, "", "").await).unwrap();
    assert_eq!(s.service.sandbox(&s.chat(chat)), (false, Some(true)));
    gate.open();
    sending.await.unwrap().unwrap();
}

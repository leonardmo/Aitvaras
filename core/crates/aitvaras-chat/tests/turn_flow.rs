//! How turns flow in a chat (chat.md: "Queue", "Stopped turns", "Usage
//! limits", "Turns the agent starts itself", "Wake-ups and schedules";
//! #202): with a scripted agent, the real store and the policy.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::transcript::{Marker, Row};
use aitvaras_agents::{
    AgentEvent, AgentKind, Answer, FailureKind, Role, SessionStart, ToolStatus, TurnOrigin,
    TurnOutcome, WakeReason,
};
use aitvaras_chat::{CONTINUE_TEXT, ChatError, Sent};
use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::chats::ChatStatus;
use aitvaras_store::turns::{self, TriggerKind};
use aitvaras_testkit::agent::{PANIC_TEXT, turn_ended};
use common::{FakeAgent, FakeLauncher, GatedLauncher, Setup, setup, wait_sent};

const CLAUDE: AgentKind = AgentKind::Claude;

/// A chat whose first turn runs, with its agent.
async fn running(s: &Setup, fake: &FakeLauncher, text: &str) -> (ChatId, Arc<FakeAgent>) {
    let launched = fake.launched();
    let chat = s
        .service
        .start_chat(ProjectId::GENERAL, CLAUDE, text)
        .await
        .unwrap();
    s.wait_until("the agent", |_| {
        (fake.launched() == launched + 1).then_some(())
    })
    .await;
    let agent = fake.latest();
    wait_sent(&agent, 1).await;
    (chat, agent)
}

async fn queue(s: &Setup, chat: ChatId, text: &str) -> uuid::Uuid {
    match s.service.send(chat, text).await.unwrap() {
        Sent::Queued(id) => id,
        Sent::Started => panic!("{text:?} should have queued"),
    }
}

fn queued(s: &Setup, chat: ChatId) -> Vec<String> {
    s.queue(chat).into_iter().map(|q| q.text).collect()
}

async fn idle(s: &Setup, chat: ChatId, status: ChatStatus) {
    s.wait_until("the turn to end", |s| {
        (s.chat(chat).status == status).then_some(())
    })
    .await;
}

fn user_texts(s: &Setup, chat: ChatId) -> Vec<String> {
    s.rows(chat)
        .into_iter()
        .filter_map(|row| match row {
            Row::User { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

fn triggers(s: &Setup, chat: ChatId) -> Vec<turns::ChatTrigger> {
    s.store.read(|c| turns::chat_triggers(c, chat)).unwrap()
}

fn keep_awake(s: &Setup) -> bool {
    s.store.read(turns::keep_awake).unwrap()
}

/// The agent hit its usage limit, resetting in an hour.
async fn usage_limit(s: &Setup, chat: ChatId, agent: &FakeAgent) -> (u64, u64) {
    let resets_at = s.store.now_ms() / 1000 + 3600;
    agent.emit(turn_ended(TurnOutcome::UsageLimit {
        resets_at: Some(resets_at),
        limit: Some("Weekly limit".into()),
    }));
    idle(s, chat, ChatStatus::Stopped).await;
    let seq = s.chat(chat).rows;
    s.wait_until("the auto-continue", |s| {
        triggers(s, chat)
            .iter()
            .any(|t| t.kind == TriggerKind::AutoContinue { after_seq: seq })
            .then_some(())
    })
    .await;
    assert!(matches!(
        s.rows(chat).last(),
        Some(Row::Marker(Marker::Stopped(TurnOutcome::UsageLimit { .. })))
    ));
    (seq, resets_at * 1000 + 30_000)
}

// MARK: Queue

#[tokio::test(flavor = "multi_thread")]
async fn queued_messages_go_out_in_order_one_turn_each() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "first").await;
    for text in ["two", "three", "four"] {
        queue(&s, chat, text).await;
    }
    assert_eq!(queued(&s, chat), ["two", "three", "four"]);
    assert_eq!(
        user_texts(&s, chat),
        ["first"],
        "queued messages aren't rows yet"
    );

    for n in 2..=4 {
        agent.end_turn();
        wait_sent(&agent, n).await;
    }
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    assert_eq!(agent.sent(), ["first", "two", "three", "four"]);
    assert_eq!(user_texts(&s, chat), ["first", "two", "three", "four"]);
    assert!(queued(&s, chat).is_empty());
    assert_eq!(fake.launched(), 1, "one agent for every turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn editing_holds_that_message_and_everything_behind_it() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "first").await;
    queue(&s, chat, "a").await;
    let b = queue(&s, chat, "b").await;
    queue(&s, chat, "c").await;
    s.service.hold_queued(chat, b).await.unwrap();

    agent.end_turn();
    wait_sent(&agent, 2).await;
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    assert_eq!(queued(&s, chat), ["b", "c"], "b is held, and c behind it");
    assert!(s.queue(chat)[0].held);
    // A new message in an idle chat waits behind them too.
    queue(&s, chat, "d").await;
    // A held message can't be sent now.
    assert!(matches!(
        s.service.send_queued_now(chat, b).await,
        Err(ChatError::Invalid(_))
    ));
    assert_eq!(agent.sent(), ["first", "a"]);

    s.service.save_queued(chat, b, "b, edited").await.unwrap();
    for n in 3..=5 {
        wait_sent(&agent, n).await;
        agent.end_turn();
    }
    idle(&s, chat, ChatStatus::Idle).await;
    assert_eq!(agent.sent(), ["first", "a", "b, edited", "c", "d"]);

    // An edit that is cancelled lets the message go as it was.
    let (chat, agent) = running(&s, &fake, "again").await;
    let e = queue(&s, chat, "e").await;
    s.service.hold_queued(chat, e).await.unwrap();
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.service.release_queued(chat, e).await.unwrap();
    wait_sent(&agent, 2).await;
    assert_eq!(agent.sent(), ["again", "e"]);
    // Bogus IDs and empty edits are refused.
    let bogus = uuid::Uuid::from_u128(7);
    assert!(s.service.hold_queued(chat, bogus).await.is_err());
    assert!(matches!(
        s.service.save_queued(chat, e, "  ").await,
        Err(ChatError::Invalid(_))
    ));
}

/// #463: the app that edits is gone (closed, killed, out of reach) and
/// never saves or cancels. The hold ends with its lease.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_whose_app_never_comes_back_lets_the_queue_go_on() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    s.service.set_edit_lease(Duration::from_millis(300));
    let (chat, agent) = running(&s, &fake, "first").await;
    let a = queue(&s, chat, "a").await;
    queue(&s, chat, "b").await;
    s.service.hold_queued(chat, a).await.unwrap();
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    assert!(s.queue(chat)[0].held, "held while the lease runs");

    wait_sent(&agent, 2).await;
    assert_eq!(agent.sent(), ["first", "a"], "as it was, like Cancel");
    agent.end_turn();
    wait_sent(&agent, 3).await;
    assert_eq!(agent.sent(), ["first", "a", "b"]);
}

/// The editing app renews the hold while its editor is open: the edit
/// outlasts a lease, and ends one lease after the last renewal.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_that_is_renewed_outlasts_its_lease() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    s.service.set_edit_lease(Duration::from_millis(500));
    let (chat, agent) = running(&s, &fake, "first").await;
    let a = queue(&s, chat, "a").await;
    s.service.hold_queued(chat, a).await.unwrap();
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    // Renewals never fall on the end of a lease, so a timer that ignored
    // them would let the message go between two of them.
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(s.queue(chat)[0].held, "still held before the renewal");
        assert_eq!(agent.sent(), ["first"]);
        s.service.hold_queued(chat, a).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(s.queue(chat)[0].held, "1.6 s in, nothing went out");
    assert_eq!(agent.sent(), ["first"]);

    // Save ends the lease with the hold: nothing releases a later edit early.
    s.service.save_queued(chat, a, "a, edited").await.unwrap();
    wait_sent(&agent, 2).await;
    assert_eq!(agent.sent(), ["first", "a, edited"]);
}

/// A moving chat's queue can't change, so a lease that ends then can't
/// free the message. When the Move fails, the edit still ends.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_left_during_a_move_that_fails_still_ends() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    s.service.set_edit_lease(Duration::from_millis(200));
    let (chat, agent) = running(&s, &fake, "first").await;
    let a = queue(&s, chat, "a").await;
    s.service.hold_queued(chat, a).await.unwrap();
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    let the_move = uuid::Uuid::from_u128(463);
    s.service.freeze(chat, the_move, "peer").await.unwrap();
    // The editor's own release is refused, and so is the lease's end.
    assert!(s.service.release_queued(chat, a).await.is_err());
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(s.queue(chat)[0].held);

    assert!(s.service.unfreeze(the_move).await.unwrap());
    s.wait_until("the edit to end", |s| {
        s.queue(chat).iter().all(|q| !q.held).then_some(())
    })
    .await;
}

/// No edit survives a restart of the core: the message is free again and
/// the queue waits for the user, as after a stop.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_ends_an_edit_and_pauses_the_queue() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "first").await;
    let a = queue(&s, chat, "a").await;
    s.service.hold_queued(chat, a).await.unwrap();
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    // A chat with a queue nobody was editing isn't touched.
    let (other, other_agent) = running(&s, &fake, "other").await;
    other_agent.end_turn();
    idle(&s, other, ChatStatus::Idle).await;

    s.service.recover().await.unwrap();
    assert!(!s.queue(chat)[0].held);
    let paused = |chat| {
        s.store
            .read(|c| aitvaras_store::turns::queue_paused(c, chat))
            .unwrap()
    };
    assert!(paused(chat), "it says Paused, not Editing");
    assert!(!paused(other));
    assert_eq!(agent.sent(), ["first"]);
    // Send now works again.
    s.service.send_queued_now(chat, a).await.unwrap();
    wait_sent(&agent, 2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_message_never_goes_out() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "first").await;
    let a = queue(&s, chat, "a").await;
    queue(&s, chat, "b").await;
    s.service.delete_queued(chat, a).await.unwrap();
    assert!(matches!(
        s.service.delete_queued(chat, a).await,
        Err(ChatError::NotFound(_))
    ));
    agent.end_turn();
    wait_sent(&agent, 2).await;
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    assert_eq!(agent.sent(), ["first", "b"]);
}

/// "Stop and Delete" on a chat that works, with a message in its queue.
#[tokio::test(flavor = "multi_thread")]
async fn a_working_chat_is_stopped_and_deleted() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "first").await;
    queue(&s, chat, "b").await;
    s.service.stop_and_delete(chat).await.unwrap();
    assert!(agent.interrupted.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(agent.sent(), ["first"], "the queue didn't go on");
    let gone = s.service.send(chat, "later").await;
    assert!(matches!(gone, Err(ChatError::NotFound(_))), "{gone:?}");
}

/// The agent doesn't end its turn: the chat stays and the user reads why.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_that_doesnt_stop_isnt_deleted() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "first").await;
    agent
        .late_interrupt
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let within = Duration::from_millis(300);
    let kept = s.service.stop_and_delete_within(chat, within).await;
    assert!(
        matches!(&kept, Err(ChatError::Invalid(why)) if why == "The chat didn't stop."),
        "{kept:?}"
    );
    assert_eq!(s.rows(chat).len(), 1, "its messages are all there");
}

/// Review of #216: a turn the agent starts itself in a paused chat leaves
/// the queue paused; the user's next message resumes it.
#[tokio::test(flavor = "multi_thread")]
async fn stop_interrupts_native_background_turns_and_keeps_the_queue_paused() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "first").await;
    queue(&s, chat, "b").await;
    s.service.stop(chat).await.unwrap();
    idle(&s, chat, ChatStatus::Stopped).await;

    // A background task finishes: the CLI tries to start a turn of its own.
    agent.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
    });
    common::poll("background process stopped", || {
        agent.shut_down.load(std::sync::atomic::Ordering::SeqCst)
    })
    .await;
    assert!(s.chat(chat).automation_paused);
    assert_eq!(queued(&s, chat), ["b"], "still paused");
    // The user's message goes out at once, then the queue goes on.
    assert_eq!(s.service.send(chat, "later").await.unwrap(), Sent::Started);
    common::poll("replacement", || fake.launched() == 2).await;
    let replacement = fake.latest();
    wait_sent(&replacement, 1).await;
    replacement.end_turn();
    wait_sent(&replacement, 2).await;
    assert_eq!(replacement.sent(), ["later", "b"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_or_stopped_turn_pauses_the_queue() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "first").await;
    queue(&s, chat, "a").await;
    queue(&s, chat, "b").await;
    agent.emit(turn_ended(TurnOutcome::Failed(FailureKind::Provider)));
    idle(&s, chat, ChatStatus::Failed).await;
    assert_eq!(queued(&s, chat), ["a", "b"], "paused");
    assert_eq!(agent.sent(), ["first"]);

    // Continue runs the stopped turn on; once it completes, the queue goes on.
    let seq = s.chat(chat).rows;
    s.service.continue_turn(chat, seq).await.unwrap();
    wait_sent(&agent, 2).await;
    agent.end_turn();
    wait_sent(&agent, 3).await;
    assert_eq!(agent.sent(), ["first", CONTINUE_TEXT, "a"]);

    // A Stop pauses it too.
    s.service.stop(chat).await.unwrap();
    idle(&s, chat, ChatStatus::Stopped).await;
    assert_eq!(queued(&s, chat), ["b"]);
    // A message sent to a paused chat goes out at once, ahead of the queue.
    assert_eq!(s.service.send(chat, "now").await.unwrap(), Sent::Started);
    wait_sent(&agent, 4).await;
    agent.end_turn();
    wait_sent(&agent, 5).await;
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    assert_eq!(agent.sent(), ["first", CONTINUE_TEXT, "a", "now", "b"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn send_now_stops_the_running_turn_and_sends_that_message() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "first").await;
    queue(&s, chat, "a").await;
    let b = queue(&s, chat, "b").await;
    s.service.send_queued_now(chat, b).await.unwrap();
    assert!(agent.interrupted.load(std::sync::atomic::Ordering::SeqCst));
    wait_sent(&agent, 2).await;
    assert_eq!(agent.sent(), ["first", "b"]);
    assert_eq!(queued(&s, chat), ["a"]);
    agent.end_turn();
    wait_sent(&agent, 3).await;
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    assert_eq!(agent.sent(), ["first", "b", "a"]);
    // Gone from the queue: nothing to send now.
    assert!(matches!(
        s.service.send_queued_now(chat, b).await,
        Err(ChatError::NotFound(_))
    ));
}

// MARK: Continue and Retry

#[tokio::test(flavor = "multi_thread")]
async fn a_double_clicked_continue_sends_once() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "work").await;
    s.service.stop(chat).await.unwrap();
    idle(&s, chat, ChatStatus::Stopped).await;
    let seq = s.chat(chat).rows;

    let (a, b) = tokio::join!(
        s.service.continue_turn(chat, seq),
        s.service.continue_turn(chat, seq)
    );
    a.unwrap();
    b.unwrap();
    wait_sent(&agent, 2).await;
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    // A third click, a Retry on the same row: nothing more goes out.
    s.service.continue_turn(chat, seq).await.unwrap();
    s.service.retry(chat, seq).await.unwrap();
    assert_eq!(agent.sent(), ["work", CONTINUE_TEXT]);
    assert_eq!(user_texts(&s, chat), ["work", CONTINUE_TEXT]);
    // A row where nothing stopped can't be continued.
    let last = s.chat(chat).rows;
    assert!(matches!(
        s.service.continue_turn(chat, last).await,
        Err(ChatError::NotStopped)
    ));
    assert!(matches!(
        s.service.continue_turn(chat, 1).await,
        Err(ChatError::NotStopped)
    ));
}

/// A message another device kept while this one was offline: resent
/// after a lost reply, whether it queues or starts a turn, it goes out once.
#[tokio::test(flavor = "multi_thread")]
async fn a_resent_delivery_goes_out_once() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "work").await;

    // The chat is busy: it queues, once.
    let queued = uuid::Uuid::from_u128(1);
    let (a, b) = tokio::join!(
        s.service.deliver(chat, queued, "from the laptop"),
        s.service.deliver(chat, queued, "from the laptop")
    );
    a.unwrap();
    b.unwrap();
    s.service
        .deliver(chat, queued, "from the laptop")
        .await
        .unwrap();
    assert_eq!(s.queue(chat).len(), 1);
    agent.end_turn();
    wait_sent(&agent, 2).await;
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.service
        .deliver(chat, queued, "from the laptop")
        .await
        .unwrap();

    // The chat is idle: it starts a turn, once.
    let direct = uuid::Uuid::from_u128(2);
    s.service.deliver(chat, direct, "and this").await.unwrap();
    s.service.deliver(chat, direct, "and this").await.unwrap();
    wait_sent(&agent, 3).await;
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.service.deliver(chat, direct, "and this").await.unwrap();
    assert_eq!(agent.sent(), ["work", "from the laptop", "and this"]);
    assert!(s.queue(chat).is_empty());

    // Garbage is refused, and refused deliveries aren't remembered.
    let empty = uuid::Uuid::from_u128(3);
    assert!(matches!(
        s.service.deliver(chat, empty, "  ").await,
        Err(ChatError::Invalid(_))
    ));
    assert!(matches!(
        s.service
            .deliver(ChatId::new(s.ids.as_ref()), empty, "hi")
            .await,
        Err(ChatError::NotFound("chat"))
    ));
    assert!(!s.store.read(|c| turns::was_delivered(c, empty)).unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_resends_the_original_message() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "build the site").await;
    agent.emit(AgentEvent::Exited {
        failure: Some(FailureKind::Offline),
    });
    idle(&s, chat, ChatStatus::Failed).await;
    let seq = s.chat(chat).rows;
    s.service.retry(chat, seq).await.unwrap();
    s.wait_until("a new agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    let agent = fake.latest();
    wait_sent(&agent, 1).await;
    assert_eq!(agent.sent(), ["build the site"]);
    assert_eq!(user_texts(&s, chat), ["build the site", "build the site"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_attachment_only_message_survives_and_retry_reuses_its_file() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "First").await;
    let file = s
        .service
        .stage_attachment_data("notes.txt".into(), b"example".to_vec())
        .await
        .unwrap();
    let result = s
        .service
        .send_with(chat, "", vec![file.id], Default::default())
        .await
        .unwrap();
    let Sent::Queued(queued) = result else {
        panic!("attachment did not queue")
    };
    let saved = s.queue(chat);
    assert_eq!(saved[0].id, queued);
    assert_eq!(saved[0].attachments[0].id, file.id);
    assert!(s.service.attachments().staged_file(&file).is_none());
    assert!(s.service.attachments().original(chat, &file).is_some());
    s.service.hold_queued(chat, queued).await.unwrap();
    s.service.save_queued(chat, queued, "").await.unwrap();

    agent.end_turn();
    wait_sent(&agent, 2).await;
    assert_eq!(agent.attachments.lock().unwrap()[1].len(), 1);
    agent.emit(AgentEvent::Exited {
        failure: Some(FailureKind::Offline),
    });
    idle(&s, chat, ChatStatus::Failed).await;
    s.service.retry(chat, s.chat(chat).rows).await.unwrap();
    s.wait_until("a new agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    let retry = fake.latest();
    wait_sent(&retry, 1).await;
    let attached = retry.attachments.lock().unwrap();
    assert_eq!(attached[0].len(), 1);
    assert_eq!(std::fs::read(&attached[0][0].original).unwrap(), b"example");
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_queued_attachment_removes_its_file() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, _) = running(&s, &fake, "First").await;
    let file = s
        .service
        .stage_attachment_data("notes.txt".into(), b"example".to_vec())
        .await
        .unwrap();
    let Sent::Queued(id) = s
        .service
        .send_with(chat, "", vec![file.id], Default::default())
        .await
        .unwrap()
    else {
        panic!("attachment did not queue");
    };
    s.service.delete_queued(chat, id).await.unwrap();
    assert!(s.queue(chat).is_empty());
    assert!(s.service.attachments().original(chat, &file).is_none());
}

/// The attempt and its turn's first row are stored together; the app
/// quits before the agent got the message. After the restart, the old
/// row's Continue does nothing, and the new stop can be continued once.
#[tokio::test(flavor = "multi_thread")]
async fn a_crash_between_journaling_and_sending_never_sends_twice() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, _) = running(&s, &fake, "work").await;
    s.service.stop(chat).await.unwrap();
    idle(&s, chat, ChatStatus::Stopped).await;
    let seq = s.chat(chat).rows;

    // The next agent never finishes starting.
    let gated = GatedLauncher::new();
    let s = s.restart(gated.clone()).await;
    s.service.continue_turn(chat, seq).await.unwrap();
    common::poll("the launch", || {
        gated.waiting.load(std::sync::atomic::Ordering::SeqCst) == 1
    })
    .await;
    assert_eq!(s.chat(chat).status, ChatStatus::Running);
    assert_eq!(user_texts(&s, chat), ["work", CONTINUE_TEXT]);

    let after = Arc::new(FakeLauncher::default());
    let s = s.restart(after.clone()).await;
    assert_eq!(s.chat(chat).status, ChatStatus::Stopped);
    // The journaled click is spent: a repeat sends nothing.
    s.service.continue_turn(chat, seq).await.unwrap();
    s.service.retry(chat, seq).await.unwrap();
    assert_eq!(after.launched(), 0);
    assert_eq!(gated.inner.launched(), 0, "the first attempt never sent");

    let quit = s.chat(chat).rows;
    s.service.continue_turn(chat, quit).await.unwrap();
    s.wait_until("the agent", |_| (after.launched() == 1).then_some(()))
        .await;
    assert_eq!(wait_sent(&after.latest(), 1).await, [CONTINUE_TEXT]);
}

// MARK: Usage limits

#[tokio::test(flavor = "multi_thread")]
async fn auto_continue_fires_exactly_once_when_the_limit_resets() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "work").await;
    let (seq, due) = usage_limit(&s, chat, &agent).await;
    assert_eq!(
        triggers(&s, chat)
            .iter()
            .map(|t| (t.kind.clone(), t.due_ms))
            .collect::<Vec<_>>(),
        [(TriggerKind::AutoContinue { after_seq: seq }, Some(due))],
        "on by default"
    );
    assert_eq!(s.service.fire_due_triggers().await, 0, "not yet");

    s.clock.set_ms(due);
    let (a, b) = tokio::join!(s.service.fire_due_triggers(), s.service.fire_due_triggers());
    assert_eq!(a + b, 1);
    wait_sent(&agent, 2).await;
    assert!(triggers(&s, chat).is_empty());
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.clock.advance_ms(3_600_000);
    assert_eq!(s.service.fire_due_triggers().await, 0);
    assert_eq!(agent.sent(), ["work", CONTINUE_TEXT]);
}

fn figures(five_hours: (f64, u64), week: (f64, u64)) -> AgentEvent {
    use aitvaras_model::{FIVE_HOURS, UsageLimit, WEEK};
    let limits = [(FIVE_HOURS, five_hours), (WEEK, week)];
    AgentEvent::RateLimit(aitvaras_agents::RateLimit {
        window: Some("secondary".into()),
        rejected: false,
        resets_at: Some(week.1),
        limits: limits
            .into_iter()
            .filter_map(|(length, (used, resets))| UsageLimit::window(length, used, Some(resets)))
            .collect(),
    })
}

/// What the chat's auto-continue waits for, and until when (Unix seconds).
fn plan(s: &Setup, chat: ChatId) -> (Option<String>, Option<u64>) {
    let all = triggers(s, chat);
    assert_eq!(all.len(), 1);
    let due = all[0].due_ms.map(|due| (due - 30_000) / 1000);
    (all[0].limit.clone(), due)
}

/// Codex said neither which limit it was nor when it resets, and the last
/// figures were 98% of 5 hours and 15% of the week: the chat waited a week.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_that_names_no_limit_waits_for_the_fullest_one() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let now = s.store.now_ms() / 1000;
    let (soon, week) = (now + 2 * 3600, now + 7 * 86_400);
    let five = || Some("5-hour limit".to_owned());
    let (chat, agent) = running(&s, &fake, "work").await;
    agent.emit(figures((98.0, soon), (15.0, week)));
    agent.emit(turn_ended(TurnOutcome::UsageLimit {
        resets_at: None,
        limit: None,
    }));
    idle(&s, chat, ChatStatus::Stopped).await;
    s.wait_until("the plan", |s| {
        (!triggers(s, chat).is_empty()).then_some(())
    })
    .await;
    assert_eq!(plan(&s, chat), (five(), Some(soon)));
    let Some(Row::Marker(Marker::Stopped(stopped))) = s.rows(chat).pop() else {
        panic!("no stop");
    };
    assert_eq!(
        stopped,
        TurnOutcome::UsageLimit {
            resets_at: Some(soon),
            limit: five()
        }
    );

    // Newer figures move the time, and can name another limit.
    let becomes = async |event: AgentEvent, limit: &str, at: u64| {
        agent.emit(event);
        s.wait_until("the new plan", |s| {
            (plan(s, chat) == (Some(limit.to_owned()), Some(at))).then_some(())
        })
        .await;
    };
    let later = soon + 600;
    becomes(figures((100.0, later), (15.0, week)), "5-hour limit", later).await;
    becomes(figures((100.0, later), (100.0, week)), "Weekly limit", week).await;
    becomes(figures((100.0, soon), (20.0, week)), "5-hour limit", soon).await;
    // An early reset says nothing about the stop.
    agent.emit(figures((1.0, later), (20.0, week)));
    s.wait_until("the figures", |s| {
        let known = s
            .store
            .read(|c| aitvaras_store::usage::limits(c, &s.chat(chat).agent));
        (known.unwrap().limits[0].used_percent == 1).then_some(())
    })
    .await;
    assert_eq!(plan(&s, chat), (five(), Some(soon)));

    // Off and on again keeps the time.
    s.service.set_auto_continue(chat, false).await.unwrap();
    s.service.set_auto_continue(chat, true).await.unwrap();
    assert_eq!(plan(&s, chat), (five(), Some(soon)));
    s.clock.set_ms(soon * 1000);
    assert_eq!(s.service.fire_due_triggers().await, 0);
    s.clock.advance_ms(30_000);
    assert_eq!(s.service.fire_due_triggers().await, 1);
    wait_sent(&agent, 2).await;
}

/// The agent said which limit it was. Older figures, and those of another
/// agent, leave it at that.
#[tokio::test(flavor = "multi_thread")]
async fn a_named_limit_stays_the_plan() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let now = s.store.now_ms() / 1000;
    let (soon, week) = (now + 2 * 3600, now + 5 * 86_400);
    let (chat, agent) = running(&s, &fake, "work").await;
    agent.emit(figures((94.0, soon), (96.0, week)));
    agent.emit(turn_ended(TurnOutcome::UsageLimit {
        resets_at: Some(soon),
        limit: Some("5-hour limit".into()),
    }));
    idle(&s, chat, ChatStatus::Stopped).await;
    s.wait_until("the plan", |s| {
        (!triggers(s, chat).is_empty()).then_some(())
    })
    .await;
    let named = (Some("5-hour limit".to_owned()), Some(soon));
    assert_eq!(plan(&s, chat), named);

    let other = s
        .service
        .start_chat(ProjectId::GENERAL, AgentKind::Codex, "other")
        .await
        .unwrap();
    s.wait_until("the other agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    fake.latest().emit(figures((100.0, soon), (100.0, week)));
    let codex = s.chat(other).agent;
    s.wait_until("its figures", |s| {
        let known = s.store.read(|c| aitvaras_store::usage::limits(c, &codex));
        (!known.unwrap().limits.is_empty()).then_some(())
    })
    .await;
    assert_eq!(plan(&s, chat), named, "not its limits");
}

/// Without a time nothing is guessed, and a reset that has passed is none
/// (#638): the chat would go on at once, again and again.
#[tokio::test(flavor = "multi_thread")]
async fn a_passed_or_unknown_reset_plans_no_time() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let now = s.store.now_ms() / 1000;
    let (chat, agent) = running(&s, &fake, "work").await;
    agent.emit(figures((98.0, now - 60), (70.0, now - 5)));
    agent.emit(turn_ended(TurnOutcome::UsageLimit {
        resets_at: Some(now - 60),
        limit: None,
    }));
    idle(&s, chat, ChatStatus::Stopped).await;
    s.wait_until("the plan", |s| {
        (!triggers(s, chat).is_empty()).then_some(())
    })
    .await;
    assert_eq!(plan(&s, chat), (None, None));
    s.clock.advance_ms(30 * 86_400_000);
    assert_eq!(s.service.fire_due_triggers().await, 0);

    // The answer to the question for new figures gives it one.
    let now = s.store.now_ms() / 1000;
    agent.emit(figures((100.0, now + 5), (70.0, now + 9000)));
    s.wait_until("the plan's time", |s| triggers(s, chat)[0].due_ms)
        .await;
    let due = triggers(&s, chat)[0].due_ms.unwrap();
    assert!(due >= now * 1000 + 60_000, "the shortest wait");
    assert_eq!(triggers(&s, chat)[0].limit.as_deref(), Some("5-hour limit"));
}

/// Neither a limit with room left nor another one than the agent named is the
/// one a chat stopped at. Each of these waited for the week.
#[tokio::test(flavor = "multi_thread")]
async fn a_limit_with_room_is_never_guessed() {
    let five = "5-hour limit";
    for (used, passed, resets, named) in [
        (100.0, true, true, Some(five)),
        (98.0, true, false, Some(five)),
        (20.0, false, false, None),
    ] {
        let fake = Arc::new(FakeLauncher::default());
        let s = setup(fake.clone()).await;
        let now = s.store.now_ms() / 1000;
        let (soon, week) = (now + 3600, now + 5 * 86_400);
        let first = if passed { now - 1 } else { soon };
        let (chat, agent) = running(&s, &fake, "work").await;
        agent.emit(figures((used, first), (60.0, week)));
        agent.emit(turn_ended(TurnOutcome::UsageLimit {
            resets_at: resets.then_some(first),
            limit: named.map(str::to_owned),
        }));
        idle(&s, chat, ChatStatus::Stopped).await;
        s.wait_until("the plan", |s| {
            (!triggers(s, chat).is_empty()).then_some(())
        })
        .await;
        assert_eq!(plan(&s, chat), (named.map(str::to_owned), None));
        // New figures that say which one it is give it a time.
        agent.emit(figures((96.0, soon), (60.0, week)));
        s.wait_until("the time", |s| {
            (plan(s, chat) == (Some(five.to_owned()), Some(soon))).then_some(())
        })
        .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_continue_survives_a_restart_and_a_click_spends_it() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "work").await;
    let (seq, due) = usage_limit(&s, chat, &agent).await;
    let s = s.restart(fake.clone()).await;
    assert_eq!(triggers(&s, chat).len(), 1, "stored");

    // The user continues by hand before the reset: the auto-continue is
    // spent with that click.
    s.service.continue_turn(chat, seq).await.unwrap();
    s.wait_until("a new agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    let agent = fake.latest();
    wait_sent(&agent, 1).await;
    assert!(triggers(&s, chat).is_empty());
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.clock.set_ms(due);
    assert_eq!(s.service.fire_due_triggers().await, 0);
    assert_eq!(agent.sent(), [CONTINUE_TEXT]);
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_continue_can_be_turned_off_and_on() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "work").await;
    let (_, due) = usage_limit(&s, chat, &agent).await;
    s.service.set_auto_continue(chat, false).await.unwrap();
    assert!(triggers(&s, chat).is_empty());
    s.clock.set_ms(due);
    assert_eq!(s.service.fire_due_triggers().await, 0);
    s.service.set_auto_continue(chat, true).await.unwrap();
    assert_eq!(s.service.fire_due_triggers().await, 1);
    wait_sent(&agent, 2).await;
    // Not after a turn that didn't stop at a limit.
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    assert!(matches!(
        s.service.set_auto_continue(chat, true).await,
        Err(ChatError::NotStopped)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn keep_awake_is_released_when_the_continuation_starts_or_is_cancelled() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "work").await;
    let (_, due) = usage_limit(&s, chat, &agent).await;
    assert!(!keep_awake(&s));
    s.service.set_keep_awake(chat, true).await.unwrap();
    assert!(keep_awake(&s));
    s.clock.set_ms(due);
    assert_eq!(s.service.fire_due_triggers().await, 1);
    assert!(!keep_awake(&s), "released when the continuation starts");
    wait_sent(&agent, 2).await;

    // Another limit; this time the user cancels the auto-continue.
    let (_, _) = usage_limit(&s, chat, &agent).await;
    s.service.set_keep_awake(chat, true).await.unwrap();
    s.service.set_auto_continue(chat, false).await.unwrap();
    assert!(!keep_awake(&s), "released with the cancel");
    assert!(matches!(
        s.service.set_keep_awake(chat, true).await,
        Err(ChatError::Invalid(_))
    ));
    // Turning keep-awake off by itself keeps the auto-continue.
    s.service.set_auto_continue(chat, true).await.unwrap();
    s.service.set_keep_awake(chat, true).await.unwrap();
    s.service.set_keep_awake(chat, false).await.unwrap();
    assert!(!keep_awake(&s));
    assert_eq!(triggers(&s, chat).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn continue_with_another_agent_carries_the_catch_up() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "plan the garden").await;
    agent.emit(AgentEvent::SessionStarted {
        session: "native-1".into(),
    });
    agent.emit(AgentEvent::Message {
        item: "m1".into(),
        role: Role::Assistant,
        text: "Start with the beds by the fence.".into(),
        input: None,
        commentary: false,
    });
    let (seq, _) = usage_limit(&s, chat, &agent).await;

    s.service
        .continue_with(chat, seq, AgentKind::Codex)
        .await
        .unwrap();
    s.wait_until("the new agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    assert!(agent.shut_down.load(std::sync::atomic::Ordering::SeqCst));
    let codex = fake.latest();
    assert_eq!(wait_sent(&codex, 1).await, [CONTINUE_TEXT]);
    assert_eq!(fake.starts.lock().unwrap()[1], SessionStart::New);
    let catch_up = codex.catch_ups()[0].clone().unwrap();
    assert!(
        catch_up.contains("switched from Claude Code to Codex"),
        "{catch_up}"
    );
    assert!(catch_up.contains("User:\nplan the garden"), "{catch_up}");
    assert!(
        catch_up.contains("Agent:\nStart with the beds by the fence."),
        "{catch_up}"
    );
    let record = s.chat(chat);
    assert_eq!(record.agent, "codex", "from now on");
    assert!(triggers(&s, chat).is_empty(), "the auto-continue is spent");

    // The catch-up went once; a repeat click does nothing.
    codex.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.service
        .continue_with(chat, seq, AgentKind::Claude)
        .await
        .unwrap();
    assert_eq!(fake.launched(), 2);
    assert_eq!(s.chat(chat).agent, "codex", "nothing switches back");
    s.service.send(chat, "next").await.unwrap();
    wait_sent(&codex, 2).await;
    assert_eq!(codex.catch_ups()[1], None);
}

// MARK: Wake-ups

/// The agent sets a wake-up, and the CLI accepts it.
fn schedule_wakeup(agent: &FakeAgent, delay_s: u64, prompt: &str) {
    wakeup_call(agent, delay_s, prompt, ToolStatus::Succeeded);
}

fn wakeup_call(agent: &FakeAgent, delay_s: u64, prompt: &str, status: ToolStatus) {
    agent.emit(AgentEvent::ToolStarted {
        call: "w1".into(),
        name: "ScheduleWakeup".into(),
        input: serde_json::json!({
            "delaySeconds": delay_s,
            "prompt": prompt,
            "reason": "waiting for the build",
        }),
    });
    agent.emit(AgentEvent::ToolFinished {
        call: "w1".into(),
        status,
        output: serde_json::Value::Null,
    });
}

/// Review of #216: a wake-up belongs to the CLI process that set it. After
/// a restart, the next turn's new process never fired it, so the core does.
#[tokio::test(flavor = "multi_thread")]
async fn a_wakeup_fires_after_a_restart_even_when_the_chat_ran_again() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch the build").await;
    schedule_wakeup(&agent, 600, "Check the build again.");
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    let due = s.store.now_ms() + 600_000;

    let s = s.restart(fake.clone()).await;
    s.service.send(chat, "and the tests?").await.unwrap();
    s.wait_until("the new process", |_| (fake.launched() == 2).then_some(()))
        .await;
    let fresh = fake.latest();
    wait_sent(&fresh, 1).await;
    fresh.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;

    // Well past the grace a CLI gets to fire its own wake-up.
    s.clock.set_ms(due + 11 * 60_000);
    assert_eq!(s.service.fire_due_triggers().await, 1);
    assert_eq!(
        wait_sent(&fresh, 2).await,
        ["and the tests?", "Check the build again."]
    );
    assert!(triggers(&s, chat).is_empty());
}

/// The same after Continue with another agent: Codex never fires Claude
/// Code's wake-up.
#[tokio::test(flavor = "multi_thread")]
async fn a_wakeup_fires_after_continue_with_another_agent() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch the build").await;
    schedule_wakeup(&agent, 600, "Check the build again.");
    let due = s.store.now_ms() + 600_000;
    let (seq, _) = usage_limit(&s, chat, &agent).await;
    s.service
        .continue_with(chat, seq, AgentKind::Codex)
        .await
        .unwrap();
    s.wait_until("the new agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    let codex = fake.latest();
    wait_sent(&codex, 1).await;
    codex.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;

    s.clock.set_ms(due);
    assert_eq!(s.service.fire_due_triggers().await, 1);
    assert_eq!(wait_sent(&codex, 2).await[1], "Check the build again.");
}

/// Review of #216: a wake-up the user or the policy denied, or that failed,
/// is never stored, so it never fires.
#[tokio::test(flavor = "multi_thread")]
async fn a_denied_or_failed_wakeup_is_not_stored() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch").await;
    wakeup_call(
        &agent,
        60,
        "Denied.",
        ToolStatus::Denied {
            reason: "no".into(),
        },
    );
    wakeup_call(&agent, 60, "Failed.", ToolStatus::Failed);
    // Started, then the turn is stopped before it ran.
    agent.emit(AgentEvent::ToolStarted {
        call: "w9".into(),
        name: "ScheduleWakeup".into(),
        input: serde_json::json!({ "delaySeconds": 60, "prompt": "Never ran." }),
    });
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    assert!(triggers(&s, chat).is_empty(), "{:?}", triggers(&s, chat));
    let s = s.restart(fake.clone()).await;
    s.clock.advance_ms(3_600_000);
    assert_eq!(s.service.fire_due_triggers().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wakeup_survives_a_restart_and_starts_an_autonomous_turn() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch the build").await;
    schedule_wakeup(&agent, 600, "Check the build again.");
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    let due = s.store.now_ms() + 600_000;
    assert_eq!(
        triggers(&s, chat)
            .iter()
            .map(|t| (t.kind.clone(), t.due_ms))
            .collect::<Vec<_>>(),
        [(
            TriggerKind::Wakeup {
                prompt: "Check the build again.".into()
            },
            Some(due)
        )]
    );

    let s = s.restart(fake.clone()).await;
    assert_eq!(s.service.fire_due_triggers().await, 0, "not due yet");
    s.clock.set_ms(due);
    assert_eq!(s.service.fire_due_triggers().await, 1);
    s.wait_until("the agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    let agent = fake.latest();
    assert_eq!(wait_sent(&agent, 1).await, ["Check the build again."]);
    // A compact marker, not a user bubble.
    let rows = s.rows(chat);
    assert!(matches!(
        rows.last(),
        Some(Row::Marker(Marker::Autonomous(WakeReason::Wakeup)))
    ));
    assert_eq!(user_texts(&s, chat), ["watch the build"]);
    assert!(triggers(&s, chat).is_empty());
    assert_eq!(s.service.fire_due_triggers().await, 0, "fired once");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wakeup_its_running_cli_fires_is_not_fired_again() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch").await;
    schedule_wakeup(&agent, 60, "Look again.");
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.clock.advance_ms(61_000);
    // The CLI still runs: the wake-up is its own.
    assert_eq!(s.service.fire_due_triggers().await, 0);
    agent.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::Wakeup),
    });
    s.wait_until("the native wake-up", |s| {
        triggers(s, chat).is_empty().then_some(())
    })
    .await;
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.clock.advance_ms(3_600_000);
    assert_eq!(s.service.fire_due_triggers().await, 0);
    assert_eq!(agent.sent(), ["watch"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn archiving_a_chat_removes_its_wakeups_and_auto_continue() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch").await;
    schedule_wakeup(&agent, 600, "Later.");
    let (_, due) = usage_limit(&s, chat, &agent).await;
    assert_eq!(triggers(&s, chat).len(), 2);
    s.service.set_keep_awake(chat, true).await.unwrap();
    s.service.set_archived(chat, true).await.unwrap();
    assert!(s.chat(chat).archived);
    assert!(s.store.read(turns::keep_awake_chats).unwrap().is_empty());
    let refused = s
        .store
        .write(move |ctx| {
            turns::add_trigger(
                ctx,
                chat,
                &TriggerKind::Wakeup {
                    prompt: "Too late".into(),
                },
                Some(due),
            )
        })
        .await;
    assert!(refused.is_err());
    assert!(triggers(&s, chat).is_empty());
    s.clock.set_ms(due + 600_000);
    assert_eq!(s.service.fire_due_triggers().await, 0);
    s.service.set_archived(chat, false).await.unwrap();
    assert_eq!(s.service.fire_due_triggers().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn bogus_wakeups_are_ignored() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch").await;
    for input in [
        serde_json::json!({ "prompt": "no delay" }),
        serde_json::json!({ "delaySeconds": 60 }),
        serde_json::json!({ "delaySeconds": "soon", "prompt": "x" }),
        serde_json::json!({ "delaySeconds": 60, "prompt": "   " }),
    ] {
        agent.emit(AgentEvent::ToolStarted {
            call: "w".into(),
            name: "ScheduleWakeup".into(),
            input,
        });
        agent.emit(AgentEvent::ToolFinished {
            call: "w".into(),
            status: ToolStatus::Succeeded,
            output: serde_json::Value::Null,
        });
    }
    // A delay outside Claude Code's range is clamped.
    schedule_wakeup(&agent, 1_000_000, "Much later.");
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    let stored = triggers(&s, chat);
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].due_ms, Some(s.store.now_ms() + 3_600_000));
}

/// Review of #216: whether Claude Code fires a wake-up itself in the mode
/// Aitvaras runs it is unknown. If the process that set it hasn't fired it
/// by the end of the grace, the core does, instead of losing it.
#[tokio::test(flavor = "multi_thread")]
async fn a_wakeup_its_cli_never_fired_is_fired_after_the_grace() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch").await;
    schedule_wakeup(&agent, 60, "Look again.");
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    let due = s.store.now_ms() + 60_000;
    s.clock.set_ms(due);
    assert_eq!(s.service.fire_due_triggers().await, 0, "the CLI's own");
    s.clock.set_ms(due + 11 * 60_000);
    assert_eq!(s.service.fire_due_triggers().await, 1);
    assert_eq!(wait_sent(&agent, 2).await, ["watch", "Look again."]);
    assert!(triggers(&s, chat).is_empty());
}

/// Review of #216: a due trigger that can't fire yet doesn't keep the
/// trigger loop busy. It waits until the chat changes, or a minute; one
/// its CLI may still fire waits until the grace ends.
#[tokio::test(flavor = "multi_thread")]
async fn a_trigger_that_cant_fire_yet_waits_instead_of_retrying() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch the build").await;
    schedule_wakeup(&agent, 600, "Check the build again.");
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    let due = s.store.now_ms() + 600_000;

    // Its CLI may still fire it: the loop looks again when the grace ends.
    s.clock.set_ms(due);
    assert_eq!(s.service.fire_due_triggers().await, 0);
    assert_eq!(
        s.service.next_trigger_ms().await,
        Some(due + 10 * 60_000 + 1)
    );

    // After a restart it's the core's, but the chat is busy.
    let s = s.restart(fake.clone()).await;
    s.service.send(chat, "and the tests?").await.unwrap();
    s.wait_until("the new process", |_| (fake.launched() == 2).then_some(()))
        .await;
    let fresh = fake.latest();
    wait_sent(&fresh, 1).await;
    assert_eq!(s.service.fire_due_triggers().await, 0);
    let now = s.store.now_ms();
    assert!(
        s.service
            .next_trigger_ms()
            .await
            .is_some_and(|at| at >= now + 60_000),
        "no retry before a minute or a change"
    );
    // The turn ends: the chat changed, and it fires.
    fresh.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    assert_eq!(s.service.fire_due_triggers().await, 1);
    assert_eq!(wait_sent(&fresh, 2).await[1], "Check the build again.");
}

/// Review of #216: Retry resends what the stopped turn was started with.
/// A wake-up turn that failed is retried with its prompt.
#[tokio::test(flavor = "multi_thread")]
async fn retry_after_a_wakeup_turn_resends_its_prompt() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch the build").await;
    schedule_wakeup(&agent, 600, "Check the build again.");
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    let due = s.store.now_ms() + 600_000;
    let s = s.restart(fake.clone()).await;
    s.clock.set_ms(due);
    assert_eq!(s.service.fire_due_triggers().await, 1);
    s.wait_until("the agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    let woken = fake.latest();
    wait_sent(&woken, 1).await;
    woken.emit(AgentEvent::Exited {
        failure: Some(FailureKind::Offline),
    });
    idle(&s, chat, ChatStatus::Failed).await;
    let seq = s.chat(chat).rows;
    s.service.retry(chat, seq).await.unwrap();
    s.wait_until("a new agent", |_| (fake.launched() == 3).then_some(()))
        .await;
    assert_eq!(
        wait_sent(&fake.latest(), 1).await,
        ["Check the build again."]
    );
}

/// A turn the agent started itself had no message: there's nothing to
/// retry, rather than the user's older one.
#[tokio::test(flavor = "multi_thread")]
async fn retry_after_a_turn_the_agent_started_has_nothing_to_resend() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch").await;
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    agent.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
    });
    idle(&s, chat, ChatStatus::Running).await;
    agent.emit(AgentEvent::Exited {
        failure: Some(FailureKind::Offline),
    });
    idle(&s, chat, ChatStatus::Failed).await;
    let seq = s.chat(chat).rows;
    assert!(matches!(
        s.service.retry(chat, seq).await,
        Err(ChatError::Invalid(_))
    ));
    assert_eq!(agent.sent(), ["watch"]);
}

/// Review round 2 of #216: a note from Aitvaras (a Move's preparation)
/// isn't the user's message: a stopped note turn offers no Retry.
#[tokio::test(flavor = "multi_thread")]
async fn retry_after_an_aitvaras_note_has_nothing_to_resend() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch").await;
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.service
        .send_note(chat, "[Aitvaras] Commit and push your changes.")
        .await
        .unwrap();
    wait_sent(&agent, 2).await;
    agent.emit(AgentEvent::Exited {
        failure: Some(FailureKind::Offline),
    });
    idle(&s, chat, ChatStatus::Failed).await;
    let seq = s.chat(chat).rows;
    assert!(matches!(
        s.service.retry(chat, seq).await,
        Err(ChatError::Invalid(_))
    ));
    assert_eq!(user_texts(&s, chat), ["watch"]);
}

/// Review round 2 of #216: the agent's background work that shows up
/// while the user's turn runs doesn't take that turn's Retry away.
#[tokio::test(flavor = "multi_thread")]
async fn background_work_during_a_user_turn_keeps_its_retry() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "build the site").await;
    agent.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
    });
    agent.emit(AgentEvent::Exited {
        failure: Some(FailureKind::Offline),
    });
    idle(&s, chat, ChatStatus::Failed).await;
    let seq = s.chat(chat).rows;
    s.service.retry(chat, seq).await.unwrap();
    s.wait_until("a new agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    assert_eq!(wait_sent(&fake.latest(), 1).await, ["build the site"]);
}

/// Review round 2 of #216: a wake-up the CLI fires itself is retried with
/// its prompt, like one the core fires.
#[tokio::test(flavor = "multi_thread")]
async fn retry_after_a_wakeup_the_cli_fired_resends_its_prompt() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch").await;
    schedule_wakeup(&agent, 60, "Look again.");
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    agent.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::Wakeup),
    });
    s.wait_until("the native wake-up", |s| {
        triggers(s, chat).is_empty().then_some(())
    })
    .await;
    agent.emit(AgentEvent::Exited {
        failure: Some(FailureKind::Offline),
    });
    idle(&s, chat, ChatStatus::Failed).await;
    let seq = s.chat(chat).rows;
    s.service.retry(chat, seq).await.unwrap();
    s.wait_until("a new agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    assert_eq!(wait_sent(&fake.latest(), 1).await, ["Look again."]);
}

/// Review round 2 of #216: a wake-up waiting for its CLI's grace becomes
/// the core's the moment that process is replaced, and fires then, not
/// when the grace would have ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_wakeup_waiting_for_its_cli_fires_once_the_cli_is_replaced() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch the build").await;
    schedule_wakeup(&agent, 600, "Check the build again.");
    let due = s.store.now_ms() + 600_000;
    let (seq, _) = usage_limit(&s, chat, &agent).await;
    s.clock.set_ms(due);
    assert_eq!(s.service.fire_due_triggers().await, 0, "the CLI's own");
    s.service
        .continue_with(chat, seq, AgentKind::Codex)
        .await
        .unwrap();
    s.wait_until("the new agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    let codex = fake.latest();
    wait_sent(&codex, 1).await;
    codex.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.clock.set_ms(due + 60_000);
    assert_eq!(s.service.fire_due_triggers().await, 1);
    assert_eq!(wait_sent(&codex, 2).await[1], "Check the build again.");
}

/// Review round 3 of #216: a wake-up the CLI fires as the user's turn
/// starts doesn't take that turn's Retry.
#[tokio::test(flavor = "multi_thread")]
async fn a_wakeup_firing_during_a_user_turn_keeps_its_retry() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "watch").await;
    schedule_wakeup(&agent, 60, "Look again.");
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.service.send(chat, "build the site").await.unwrap();
    wait_sent(&agent, 2).await;
    agent.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::Wakeup),
    });
    s.wait_until("the native wake-up", |s| {
        triggers(s, chat).is_empty().then_some(())
    })
    .await;
    agent.emit(AgentEvent::Exited {
        failure: Some(FailureKind::Offline),
    });
    idle(&s, chat, ChatStatus::Failed).await;
    let seq = s.chat(chat).rows;
    s.service.retry(chat, seq).await.unwrap();
    s.wait_until("a new agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    assert_eq!(wait_sent(&fake.latest(), 1).await, ["build the site"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_survives_restart_and_defers_wakeups_until_resume() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "work").await;
    schedule_wakeup(&agent, 60, "Check");
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    let due = triggers(&s, chat)[0].due_ms.unwrap();
    s.service.stop(chat).await.unwrap();
    let after = Arc::new(FakeLauncher::default());
    let s = s.restart(after.clone()).await;
    s.clock.set_ms(due);
    assert!(s.chat(chat).automation_paused);
    assert_eq!(s.service.next_trigger_ms().await, None);
    assert_eq!(s.service.fire_due_triggers().await, 0);
    assert_eq!(after.launched(), 0);
    s.service.resume(chat).await.unwrap();
    let (one, two) = tokio::join!(s.service.fire_due_triggers(), s.service.fire_due_triggers());
    assert_eq!(one + two, 1);
    common::poll("wake", || after.launched() == 1).await;
    wait_sent(&after.latest(), 1).await;
    assert_eq!(after.latest().sent(), ["Check"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_holds_auto_continue_and_releases_keep_awake() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "work").await;
    let (_, due) = usage_limit(&s, chat, &agent).await;
    s.service.set_keep_awake(chat, true).await.unwrap();
    s.service.stop(chat).await.unwrap();
    s.clock.set_ms(due);
    assert!(!keep_awake(&s));
    let before = s.chat(chat).rows;
    agent.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
    });
    common::poll("background turn rejected", || {
        agent.shut_down.load(std::sync::atomic::Ordering::SeqCst)
    })
    .await;
    assert_eq!(
        s.chat(chat).rows,
        before,
        "a rejected background turn must not replace the usage limit"
    );
    assert_eq!(s.service.fire_due_triggers().await, 0);
    let (other, worker) = running(&s, &fake, "independent").await;
    assert!(!s.chat(other).automation_paused);
    assert_eq!(worker.sent(), ["independent"]);
    s.service.resume(chat).await.unwrap();
    assert_eq!(s.service.fire_due_triggers().await, 1);
    common::poll("continuation", || fake.launched() == 3).await;
    wait_sent(&fake.latest(), 1).await;
    assert_eq!(fake.latest().sent(), [CONTINUE_TEXT]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_offline_delivery_cannot_undo_a_later_stop() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "work").await;
    s.service.stop(chat).await.unwrap();
    idle(&s, chat, ChatStatus::Stopped).await;
    let id = uuid::Uuid::new_v4();
    for _ in 0..2 {
        s.service.deliver(chat, id, "offline").await.unwrap();
    }
    assert!(s.chat(chat).automation_paused);
    assert_eq!(queued(&s, chat), ["offline"]);
    s.service.resume(chat).await.unwrap();
    wait_sent(&agent, 2).await;
    assert_eq!(agent.sent(), ["work", "offline"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_does_not_wait_on_a_superseded_limit() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "work").await;
    usage_limit(&s, chat, &agent).await;
    s.service.send(chat, "new work").await.unwrap();
    wait_sent(&agent, 2).await;
    queue(&s, chat, "next").await;
    s.service.stop(chat).await.unwrap();
    idle(&s, chat, ChatStatus::Stopped).await;
    s.service.resume(chat).await.unwrap();
    assert_ne!(s.chat(chat).status, ChatStatus::Stopped);
    wait_sent(&agent, 3).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_keeps_the_usage_limit_after_a_move_notice() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "work").await;
    queue(&s, chat, "later").await;
    let (_, due) = usage_limit(&s, chat, &agent).await;
    s.service.stop(chat).await.unwrap();
    s.service
        .notice(chat, "The Move did not happen.")
        .await
        .unwrap();
    s.service.resume(chat).await.unwrap();
    assert_eq!(s.chat(chat).status, ChatStatus::Stopped);
    s.clock.set_ms(due);
    assert_eq!(s.service.fire_due_triggers().await, 1);
    wait_sent(&agent, 2).await;
    assert_eq!(agent.sent(), ["work", CONTINUE_TEXT]);
}

/// #404: "Always allow" on two waiting cards as soon as Stop has done
/// anything that can be seen, before the calls that wait notice. It comes
/// too late: each card and its entry are cancelled, no grant is stored and
/// the agent gets no Allow. The runtime has one thread, held while the
/// approvals run.
#[tokio::test]
async fn an_approval_right_after_stop_doesnt_count() {
    use aitvaras_agents::{Answer, RequestId, RequestKind};
    use aitvaras_model::{ApprovalScope, CardState, Grant, Mode, Outcome};
    use aitvaras_policy::DecisionError;
    use aitvaras_store::approvals;

    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    // In Ask, where a card's "Always allow" can store a grant.
    let chat = s
        .service
        .start_chat_in_mode(ProjectId::GENERAL, CLAUDE, "go", Some(Mode::Ask))
        .await
        .unwrap();
    s.wait_until("the agent", |_| (fake.launched() == 1).then_some(()))
        .await;
    let agent = fake.latest();
    wait_sent(&agent, 1).await;
    for tool in ["Bash", "Write"] {
        agent.emit(AgentEvent::Request {
            id: RequestId(tool.into()),
            call: None,
            kind: RequestKind::Approval {
                tool: tool.into(),
                input: serde_json::json!({"command": "make", "file_path": "/etc/x"}),
            },
        });
    }
    let cards = s
        .wait_until("both cards", |s| {
            let cards = s.store.read(approvals::pending).unwrap();
            (cards.len() == 2).then_some(cards)
        })
        .await;
    assert!(cards.iter().all(|card| card.blocked.is_none()));

    let mut stop = Box::pin(s.service.stop(chat));
    loop {
        let step = std::future::poll_fn(|cx| std::task::Poll::Ready(stop.as_mut().poll(cx))).await;
        assert!(step.is_pending(), "Stop ended before it paused the chat");
        // Its first write, without giving the other tasks a turn.
        let seen = (0..50).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(1));
            s.chat(chat).automation_paused
        });
        if seen {
            break;
        }
        tokio::task::yield_now().await;
    }
    for card in &cards {
        let (engine, id) = (s.engine.clone(), card.id);
        let answer = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(engine.approve(id, ApprovalScope::Project))
        })
        .join()
        .unwrap();
        assert!(
            matches!(
                answer,
                Err(DecisionError::AlreadyDecided(CardState::Cancelled))
            ),
            "{answer:?}"
        );
    }

    stop.await.unwrap();
    for card in &cards {
        let id = card.id;
        let stored = s.store.read(move |c| approvals::get(c, id)).unwrap();
        assert_eq!(stored.unwrap().state, CardState::Cancelled);
        let grant = Grant {
            project: ProjectId::GENERAL,
            tool: card.tool.clone(),
            definition_hash: card.definition_hash.clone(),
        };
        let granted = s
            .store
            .read(move |c| aitvaras_store::ops::has_grant(c, &grant))
            .unwrap();
        assert!(!granted, "{}", card.tool);
    }
    // Beside them only Stop's own entry.
    let entries = s.entries().into_iter();
    let calls = entries.filter(|e| e.tool != "chat.pause");
    let outcomes: Vec<_> = calls.map(|e| e.outcome).collect();
    assert_eq!(outcomes, [Outcome::Cancelled, Outcome::Cancelled]);
    let allowed = |(_, answer): &(String, Answer)| matches!(answer, Answer::Allow { .. });
    assert!(!agent.answers().iter().any(allowed));
}

/// Stop while the store is busy: an "Always allow" given while Stop still
/// waits for its first write is refused too.
#[tokio::test(flavor = "multi_thread")]
async fn an_approval_while_stop_waits_for_the_store_doesnt_count() {
    use aitvaras_agents::{RequestId, RequestKind};
    use aitvaras_model::{ApprovalScope, CardState, Mode};
    use aitvaras_policy::DecisionError;

    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let chat = s
        .service
        .start_chat_in_mode(ProjectId::GENERAL, CLAUDE, "go", Some(Mode::Ask))
        .await
        .unwrap();
    s.wait_until("the agent", |_| (fake.launched() == 1).then_some(()))
        .await;
    let agent = fake.latest();
    wait_sent(&agent, 1).await;
    agent.emit(AgentEvent::Request {
        id: RequestId("r".into()),
        call: None,
        kind: RequestKind::Approval {
            tool: "Bash".into(),
            input: serde_json::json!({"command": "make"}),
        },
    });
    let card = s.pending_card().await;

    let (release, held) = std::sync::mpsc::channel::<()>();
    s.store
        .write_detached(move |_| {
            let _ = held.recv();
            Ok(())
        })
        .unwrap();
    let stop = tokio::spawn({
        let service = s.service.clone();
        async move { service.stop(chat).await }
    });
    common::poll("Stop to reach the call", || {
        !s.engine.is_stoppable(card.invocation)
    })
    .await;
    let approval = tokio::spawn({
        let engine = s.engine.clone();
        async move { engine.approve(card.id, ApprovalScope::Project).await }
    });
    release.send(()).unwrap();
    let answer = approval.await.unwrap();
    assert!(
        matches!(
            answer,
            Err(DecisionError::AlreadyDecided(CardState::Cancelled))
        ),
        "{answer:?}"
    );
    stop.await.unwrap().unwrap();
}

/// The store can't take Stop's pause (a full disk, say). Stop reports it,
/// and the turn ends all the same: its waiting calls are gone, so it could
/// not go on.
#[tokio::test(flavor = "multi_thread")]
async fn stop_ends_the_turn_when_the_pause_cant_be_stored() {
    use aitvaras_agents::{RequestId, RequestKind};

    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "go").await;
    agent.emit(AgentEvent::Request {
        id: RequestId("r".into()),
        call: None,
        kind: RequestKind::Approval {
            tool: "Bash".into(),
            input: serde_json::json!({"command": "make"}),
        },
    });
    s.pending_card().await;
    s.store
        .write(|ctx| {
            ctx.conn().execute_batch(
                "CREATE TRIGGER full BEFORE UPDATE OF automation_paused ON chats
                 BEGIN SELECT RAISE(ABORT, 'full'); END",
            )?;
            Ok(())
        })
        .await
        .unwrap();

    assert!(s.service.stop(chat).await.is_err());
    assert!(agent.interrupted.load(std::sync::atomic::Ordering::SeqCst));
    agent.emit(turn_ended(TurnOutcome::Interrupted));
    s.wait_until("the turn to end", |s| {
        (s.chat(chat).status == ChatStatus::Stopped).then_some(())
    })
    .await;
}

// MARK: Mistakes in Aitvaras itself (#576)

/// Nothing of what a panic said is stored in the chat.
fn nothing_quoted(s: &Setup, chat: ChatId) {
    let rows = format!("{:?}", s.rows(chat));
    assert!(!rows.contains(PANIC_TEXT), "{rows}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_panic_while_sending_ends_the_turn_and_the_next_message_works() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "First").await;
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;

    *agent.panics_in.lock().unwrap() = Some("send");
    s.service.send(chat, "Second").await.unwrap();
    idle(&s, chat, ChatStatus::Failed).await;
    assert!(agent.shut_down.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(user_texts(&s, chat), ["First", "Second"]);
    assert!(matches!(
        s.rows(chat).last(),
        Some(Row::Marker(Marker::Stopped(TurnOutcome::Failed(
            FailureKind::Crashed
        ))))
    ));
    nothing_quoted(&s, chat);

    s.service.send(chat, "Third").await.unwrap();
    s.wait_until("a new agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    let agent = fake.latest();
    wait_sent(&agent, 1).await;
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    assert_eq!(user_texts(&s, chat), ["First", "Second", "Third"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_panic_while_reading_events_ends_the_turn_and_cancels_its_card() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, agent) = running(&s, &fake, "First").await;
    let (other, other_agent) = running(&s, &fake, "Another chat").await;
    fake.says(common::Says::Block);
    agent.request("1", "Bash");
    let card = s.pending_card().await;

    *agent.panics_in.lock().unwrap() = Some("next_event");
    agent.end_turn();
    idle(&s, chat, ChatStatus::Failed).await;
    assert!(agent.shut_down.load(std::sync::atomic::Ordering::SeqCst));
    let state = s
        .store
        .read(|c| aitvaras_store::approvals::get(c, card.id))
        .unwrap()
        .unwrap()
        .state;
    assert_eq!(state, aitvaras_model::CardState::Cancelled);
    assert!(
        !agent
            .answers()
            .iter()
            .any(|(_, answer)| matches!(answer, Answer::Allow { .. })),
        "a panic never says yes"
    );
    nothing_quoted(&s, chat);

    // The other chat never noticed.
    other_agent.end_turn();
    idle(&s, other, ChatStatus::Idle).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_panic_while_answering_a_request_denies_it() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (_, agent) = running(&s, &fake, "First").await;
    agent.request("1", "Bash");
    let card = s.pending_card().await;
    *agent.panics_in.lock().unwrap() = Some("answer");
    s.engine.deny(card.id, None).await.unwrap();
    common::poll("the answer", || !agent.answers().is_empty()).await;
    let answers = agent.answers();
    assert!(
        matches!(&answers[..], [(id, Answer::Deny { reason })] if id == "1" && !reason.contains(PANIC_TEXT)),
        "{answers:?}"
    );
}

/// A message sent while the broken turn's agent still shuts down must not
/// start one that nothing can stop, nor lose what comes after it.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_during_the_cleanup_after_a_panic_gets_its_own_agent() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, first) = running(&s, &fake, "First").await;
    first.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    first
        .shutdown_ms
        .store(300, std::sync::atomic::Ordering::SeqCst);
    *first.panics_in.lock().unwrap() = Some("next_event");
    first.emit(AgentEvent::ContextAdded { bytes: 1 });
    common::poll("the cleanup", || {
        first.shut_down.load(std::sync::atomic::Ordering::SeqCst)
    })
    .await;

    s.service.send(chat, "Second").await.unwrap();
    common::poll("the next agent", || fake.launched() == 2).await;
    let second = fake.latest();
    wait_sent(&second, 1).await;
    // Past the first agent's end: the new turn still runs.
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    let status = s.chat(chat).status;
    assert_eq!(status, ChatStatus::Running);
    second.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.service.send(chat, "Third").await.unwrap();
    wait_sent(&second, 2).await;
    second.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    assert_eq!(user_texts(&s, chat), ["First", "Second", "Third"]);
    s.service.shutdown().await;
    assert!(second.shut_down.load(std::sync::atomic::Ordering::SeqCst));
}

/// A panic or an error of a turn that is long over leaves the agent that
/// replaced its own alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_panic_of_a_replaced_agent_leaves_the_new_turn_alone() {
    late_end_of_a_replaced_agent(Some("send")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_error_of_a_replaced_agent_leaves_the_new_turn_alone() {
    late_end_of_a_replaced_agent(None).await;
}

async fn late_end_of_a_replaced_agent(panics_in: Option<&'static str>) {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let (chat, first) = running(&s, &fake, "First").await;
    first.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    first
        .hangs_send
        .store(true, std::sync::atomic::Ordering::SeqCst);
    *first.panics_in.lock().unwrap() = panics_in;
    s.service.send(chat, "Never answered").await.unwrap();
    idle(&s, chat, ChatStatus::Running).await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    first.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;

    s.service
        .set_agent(chat, AgentKind::Codex, "", "")
        .await
        .unwrap();
    s.service.send(chat, "Second").await.unwrap();
    common::poll("the new agent", || fake.launched() == 2).await;
    let second = fake.latest();
    wait_sent(&second, 1).await;
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    assert!(first.panics_in.lock().unwrap().is_none(), "it panicked");
    assert_eq!(s.chat(chat).status, ChatStatus::Running);
    assert_eq!(user_texts(&s, chat), ["First", "Never answered", "Second"]);
    let rows = s.rows(chat);
    assert!(
        !rows
            .iter()
            .any(|row| matches!(row, Row::Marker(Marker::Stopped(_) | Marker::Notice(_)))),
        "{rows:?}"
    );
    second.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
}

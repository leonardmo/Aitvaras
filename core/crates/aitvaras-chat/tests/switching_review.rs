//! Regressions from the review of #346: switching the agent mid-chat.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use aitvaras_agents::{AgentEvent, AgentKind, ModelInfo, Role, TurnOrigin, WakeReason};
use aitvaras_chat::handover::Choice;
use aitvaras_chat::{ChatError, HandoverAnswer};
use aitvaras_model::{ChatId, Mode, ProjectId};
use aitvaras_store::backends;
use aitvaras_store::chats::ChatStatus;
use common::{FakeAgent, FakeLauncher, Setup, setup, wait_sent};

const CLAUDE: AgentKind = AgentKind::Claude;
const CODEX: AgentKind = AgentKind::Codex;

fn model(id: &str) -> ModelInfo {
    ModelInfo {
        id: id.into(),
        aliases: Vec::new(),
        name: id.into(),
        description: String::new(),
        efforts: Vec::new(),
        default_effort: None,
        default: true,
        more: false,
    }
}

async fn with_models() -> (Setup, Arc<FakeLauncher>) {
    let fake = Arc::new(FakeLauncher::default());
    *fake.models.lock().unwrap() = vec![model("m-1")];
    *fake.version.lock().unwrap() = Some("1.0.0".into());
    let s = setup(fake.clone()).await;
    s.service.refresh_models(CLAUDE, false).await.unwrap();
    s.service.refresh_models(CODEX, false).await.unwrap();
    (s, fake)
}

async fn idle(s: &Setup, chat: ChatId, status: ChatStatus) {
    s.wait_until("the chat's status", |s| {
        (s.chat(chat).status == status).then_some(())
    })
    .await;
}

fn answer(agent: &FakeAgent, item: &str, text: &str) {
    agent.emit(AgentEvent::Message {
        item: item.into(),
        role: Role::Assistant,
        text: text.into(),
        input: None,
        commentary: false,
    });
}

async fn chat_with_history(
    s: &Setup,
    fake: &FakeLauncher,
    first: &str,
) -> (ChatId, Arc<FakeAgent>) {
    let chat = s
        .service
        .start_chat(ProjectId::GENERAL, CLAUDE, first)
        .await
        .unwrap();
    s.wait_until("the agent", |_| (fake.launched() == 1).then_some(()))
        .await;
    let agent = fake.latest();
    wait_sent(&agent, 1).await;
    agent.emit(AgentEvent::SessionStarted {
        session: "native-1".into(),
    });
    answer(&agent, "a1", "Start with the beds by the fence.");
    agent.end_turn();
    idle(s, chat, ChatStatus::Idle).await;
    (chat, agent)
}

async fn next_agent(fake: &FakeLauncher, n: usize) -> Arc<FakeAgent> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while fake.launched() < n {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for launch {n}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    fake.latest()
}

async fn long_chat(s: &Setup, fake: &FakeLauncher) -> ChatId {
    let (chat, claude) = chat_with_history(s, fake, "The task: a long garden plan.").await;
    for i in 0..6 {
        s.service
            .send(chat, &format!("question {i}: {}", "x".repeat(1_500)))
            .await
            .unwrap();
        wait_sent(&claude, i + 2).await;
        answer(
            &claude,
            &format!("q{i}"),
            &format!("answer {i}: {}", "y".repeat(1_500)),
        );
        claude.end_turn();
        idle(s, chat, ChatStatus::Idle).await;
    }
    s.store
        .write(|ctx| backends::save_window(ctx, "codex", "m-1", 2_000))
        .await
        .unwrap();
    chat
}

/// Waits until `done` holds, for state that isn't a store change (what an
/// agent received, whether it was shut down): looks again every few ms.
async fn eventually(label: &str, done: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {label}");
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

/// The agent that got a message matching `sent`, and its kind.
async fn got(fake: &FakeLauncher, sent: impl Fn(&str) -> bool) -> (Arc<FakeAgent>, AgentKind) {
    let find = || {
        let agents = fake.agents.lock().unwrap();
        let kinds = fake.kinds.lock().unwrap();
        agents
            .iter()
            .zip(kinds.iter())
            .find(|(agent, _)| agent.sent().iter().any(|text| sent(text)))
            .map(|(agent, kind)| (agent.clone(), *kind))
    };
    eventually("an agent to get the message", || find().is_some()).await;
    find().unwrap()
}

fn card(s: &Setup, chat: ChatId) -> Option<aitvaras_chat::HandoverCard> {
    s.store
        .read(|c| aitvaras_chat::handover_state(c, &s.chat(chat)))
        .unwrap()?
        .card
}

/// A switch picked during a turn; the turn ends with nothing queued.
#[tokio::test(flavor = "multi_thread")]
async fn old_agent_stops_when_the_turn_ends() {
    let (s, fake) = with_models().await;
    let chat = s
        .service
        .start_chat(ProjectId::GENERAL, CLAUDE, "plan the garden")
        .await
        .unwrap();
    let claude = next_agent(&fake, 1).await;
    wait_sent(&claude, 1).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    answer(&claude, "a1", "Beds first.");
    claude.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    eventually("the old agent to stop", || {
        claude.shut_down.load(Ordering::SeqCst)
    })
    .await;
}

/// The card is up; the user picks the old agent again instead of Cancel.
#[tokio::test(flavor = "multi_thread")]
async fn picking_the_old_agent_again_while_the_card_is_up() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    assert_eq!(s.chat(chat).status, ChatStatus::NeedsYou);
    s.service.set_agent(chat, CLAUDE, "m-1", "").await.unwrap();
    let (_, kind) = got(&fake, |text| text == "go on").await;
    assert_eq!(kind, CLAUDE);
    assert!(!s.chat(chat).switch_pending());
    assert!(card(&s, chat).is_none());
}

/// Summarize, but the old agent's CLI doesn't start.
#[tokio::test(flavor = "multi_thread")]
async fn summary_whose_agent_does_not_launch() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    fake.missing.lock().unwrap().push(CLAUDE);
    let _ = s
        .service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await;
    s.wait_until("the failed summary", |s| {
        let card = card(s, chat)?;
        (!card.summarizing && card.failed.is_some()).then_some(())
    })
    .await;
    // The card is still open on a chat that no longer works: Full access
    // isn't chosen for the held message here either (#407).
    let before = s.chat(chat).mode;
    let refused = s.service.set_mode(chat, Mode::FullAccess).await;
    assert!(matches!(refused, Err(ChatError::Invalid(_))), "{refused:?}");
    assert_eq!(s.chat(chat).mode, before);
    let returned = s
        .service
        .answer_handover(chat, HandoverAnswer::Cancel)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(returned.text, "go on");
}

/// The app quits while the summary runs.
#[tokio::test(flavor = "multi_thread")]
async fn restart_during_the_summary() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    s.service.send(chat, "second").await.unwrap();
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await
        .unwrap();
    let claude = next_agent(&fake, 2).await;
    wait_sent(&claude, 1).await;
    assert_eq!(s.chat(chat).status, ChatStatus::Running);
    let fake2 = Arc::new(FakeLauncher::default());
    *fake2.models.lock().unwrap() = vec![model("m-1")];
    *fake2.version.lock().unwrap() = Some("1.0.0".into());
    let s = s.restart(fake2.clone()).await;
    assert_eq!(s.chat(chat).status, ChatStatus::Stopped);
    let card = card(&s, chat).unwrap();
    assert!(!card.summarizing && card.failed.is_some(), "{card:?}");
    // Nobody pressed Stop, so what waits behind the card goes on.
    cancel_brings_second(&s, chat).await;
}

/// Rows this version can't read sit before the watermark.
#[tokio::test(flavor = "multi_thread")]
async fn unreadable_rows_before_the_watermark() {
    let (s, fake) = with_models().await;
    let (chat, _) = chat_with_history(&s, &fake, "plan the garden").await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "next step").await.unwrap();
    let codex = next_agent(&fake, 2).await;
    wait_sent(&codex, 1).await;
    codex.emit(AgentEvent::SessionStarted {
        session: "native-2".into(),
    });
    answer(&codex, "c1", "Beds are dug.");
    codex.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.store
        .write(move |ctx| {
            ctx.conn()
                .execute(
                    "UPDATE transcript SET row = '{\"newer\":1}' WHERE chat = ?1 AND seq IN (1, 2)",
                    [chat.as_bytes().as_slice()],
                )
                .map_err(Into::into)
                .map(|_| ())
        })
        .await
        .unwrap();
    s.service.set_agent(chat, CLAUDE, "m-1", "").await.unwrap();
    s.service.send(chat, "and now?").await.unwrap();
    let back = next_agent(&fake, 3).await;
    wait_sent(&back, 1).await;
    let catch_up = back.catch_ups()[0].clone().unwrap_or_default();
    assert!(catch_up.contains("next step"), "it never saw that message");
}

fn schedule_wakeup(agent: &FakeAgent, delay_s: u64, prompt: &str) {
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
        status: aitvaras_agents::ToolStatus::Succeeded,
        output: serde_json::Value::Null,
    });
}

/// Control for the test above: without a switch, a native start makes the
/// chat run.
#[tokio::test(flavor = "multi_thread")]
async fn control_native_start_runs() {
    let (s, fake) = with_models().await;
    let (chat, claude) = chat_with_history(&s, &fake, "plan the garden").await;
    claude.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::Wakeup),
    });
    idle(&s, chat, ChatStatus::Running).await;
}

/// The old agent's wake-up fires on the new agent.
async fn wakeup_fires_on_the_new_agent(s: &Setup, fake: &FakeLauncher, old: &FakeAgent) {
    eventually("the old agent to stop", || {
        old.shut_down.load(Ordering::SeqCst)
    })
    .await;
    let due = s.store.now_ms() + 60_000;
    s.clock.set_ms(due);
    assert_eq!(s.service.fire_due_triggers().await, 1);
    let (_, kind) = got(fake, |text| text.contains("Look again.")).await;
    assert_eq!(kind, CODEX);
}

/// The old agent set a wake-up; the switch was picked during its turn.
#[tokio::test(flavor = "multi_thread")]
async fn wakeup_after_a_switch_picked_during_the_turn() {
    let (s, fake) = with_models().await;
    let chat = s
        .service
        .start_chat(ProjectId::GENERAL, CLAUDE, "watch the build")
        .await
        .unwrap();
    let claude = next_agent(&fake, 1).await;
    wait_sent(&claude, 1).await;
    schedule_wakeup(&claude, 60, "Look again.");
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    answer(&claude, "a1", "Watching.");
    claude.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    wakeup_fires_on_the_new_agent(&s, &fake, &claude).await;
}

/// The same, but the switch was picked while the chat was idle.
#[tokio::test(flavor = "multi_thread")]
async fn wakeup_after_a_switch_picked_while_idle() {
    let (s, fake) = with_models().await;
    let chat = s
        .service
        .start_chat(ProjectId::GENERAL, CLAUDE, "watch the build")
        .await
        .unwrap();
    let claude = next_agent(&fake, 1).await;
    wait_sent(&claude, 1).await;
    schedule_wakeup(&claude, 60, "Look again.");
    answer(&claude, "a1", "Watching.");
    claude.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    wakeup_fires_on_the_new_agent(&s, &fake, &claude).await;
}

/// A command sent alone with an over-budget switch pending runs on the
/// agent the chat runs on; a message that starts with a path doesn't
/// count as one.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_alone_never_raises_the_card() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "/usage").await.unwrap();
    let (_, kind) = got(&fake, |text| text == "/usage").await;
    assert_eq!(kind, CLAUDE);
    assert_ne!(s.chat(chat).status, ChatStatus::NeedsYou);
    assert!(s.chat(chat).switch_pending(), "the switch still waits");
    idle(&s, chat, ChatStatus::Running).await;
    let claude = fake.latest();
    claude.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.service
        .send(chat, "/var/log/build.log has the errors")
        .await
        .unwrap();
    assert_eq!(
        s.chat(chat).status,
        ChatStatus::NeedsYou,
        "a path is a message"
    );
}

/// /compact with a switch pending compacts the agent the chat runs on, and
/// the switch still waits for the next message.
#[tokio::test(flavor = "multi_thread")]
async fn compact_runs_on_the_current_agent_while_a_switch_waits() {
    let (s, fake) = with_models().await;
    let (chat, _) = chat_with_history(&s, &fake, "plan the garden").await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "/compact").await.unwrap();
    let agent = next_agent(&fake, 2).await;
    wait_sent(&agent, 1).await;
    assert_eq!(fake.kinds.lock().unwrap()[1], CLAUDE);
    assert_eq!(agent.sent(), ["/compact"]);
    assert!(s.chat(chat).switch_pending(), "the switch still waits");
}

/// A summary whose turn the user stopped while the old CLI was starting:
/// the card shows it as failed and can be answered.
async fn lost_summary() -> (Setup, Arc<common::GatedLauncher>, ChatId) {
    let gated = common::GatedLauncher::new();
    *gated.inner.models.lock().unwrap() = vec![model("m-1")];
    *gated.inner.version.lock().unwrap() = Some("1.0.0".into());
    let s = setup(gated.clone()).await;
    s.service.refresh_models(CLAUDE, false).await.unwrap();
    s.service.refresh_models(CODEX, false).await.unwrap();
    gated.allow(1);
    let chat = long_chat(&s, &gated.inner).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    idle(&s, chat, ChatStatus::NeedsYou).await;
    let service = s.service.clone();
    let summarize = tokio::spawn(async move {
        service
            .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
            .await
    });
    // A launch waiting at the gate isn't a store change: look again.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while gated.waiting.load(Ordering::SeqCst) < 2 {
        assert!(tokio::time::Instant::now() < deadline, "no summary launch");
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    s.service.stop(chat).await.unwrap();
    gated.open();
    let _ = summarize.await.unwrap();
    s.wait_until("the stopped summary", |s| {
        let card = s
            .store
            .read(|c| aitvaras_chat::handover_state(c, &s.chat(chat)))
            .unwrap()?
            .card?;
        (!card.summarizing && card.failed.is_some()).then_some(())
    })
    .await;
    (s, gated, chat)
}

async fn queue_empty(s: &Setup, chat: ChatId) {
    s.wait_until("the held message to go", |s| {
        s.store
            .read(|c| aitvaras_store::turns::queue(c, chat))
            .unwrap()
            .is_empty()
            .then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shorten_after_a_stopped_summary_sends_the_message() {
    let (s, gated, chat) = lost_summary().await;
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Shorten))
        .await
        .unwrap();
    let (_, kind) = got(&gated.inner, |text| text.contains("go on")).await;
    assert_eq!(kind, CODEX);
    queue_empty(&s, chat).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn summarize_again_after_a_stopped_summary() {
    let (s, gated, chat) = lost_summary().await;
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await
        .unwrap();
    let (claude, kind) = got(&gated.inner, |text| text.contains("structured handover")).await;
    assert_eq!(kind, CLAUDE);
    answer(&claude, "s", "The plan so far: beds by the fence.");
    claude.end_turn();
    let (codex, kind) = got(&gated.inner, |text| text == "go on").await;
    assert_eq!(kind, CODEX);
    let catch_up = codex.catch_ups().into_iter().flatten().collect::<String>();
    assert!(catch_up.contains("beds by the fence"), "{catch_up}");
    queue_empty(&s, chat).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_after_a_stopped_summary_returns_the_message() {
    let (s, _, chat) = lost_summary().await;
    let returned = s
        .service
        .answer_handover(chat, HandoverAnswer::Cancel)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(returned.text, "go on");
    // The queue stays as the user's Stop left it.
    assert!(queue_paused(&s, chat));
    assert_eq!(s.chat(chat).status, ChatStatus::Stopped);
}

/// As if another device had deleted the chat's project meanwhile.
async fn its_project_is_deleted(s: &Setup, chat: ChatId) {
    s.store
        .write(move |ctx| {
            let project = ctx.create_project("Example")?.id;
            ctx.conn().execute(
                "UPDATE chats SET project = ?1 WHERE id = ?2",
                (project.as_bytes().as_slice(), chat.as_bytes().as_slice()),
            )?;
            ctx.delete_project(project)
        })
        .await
        .unwrap();
}

fn queue_paused(s: &Setup, chat: ChatId) -> bool {
    s.store
        .read(|c| aitvaras_store::turns::queue_paused(c, chat))
        .unwrap()
}

/// #489: the queue was paused for the summary. Cancel after it failed lets
/// what waits behind the returned message go on.
#[tokio::test(flavor = "multi_thread")]
async fn cancel_after_a_failed_summary_lets_the_queue_go_on() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    // Sent before the summary: sending during one already ends its pause.
    s.service.send(chat, "second").await.unwrap();
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await
        .unwrap();
    let (claude, _) = got(&fake, |text| text.contains("structured handover")).await;
    // It ends without a word.
    claude.end_turn();
    idle(&s, chat, ChatStatus::NeedsYou).await;
    let returned = s
        .service
        .answer_handover(chat, HandoverAnswer::Cancel)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(returned.text, "go on");
    // The next message gets the card, and is sent once.
    s.wait_until("the next card", |s| card(s, chat)).await;
    assert!(!queue_paused(&s, chat));
    let waits = s
        .store
        .read(|c| aitvaras_store::turns::queue(c, chat))
        .unwrap();
    assert_eq!(waits.len(), 1);
    assert_eq!(waits[0].text, "second");
}

/// Cancels the card and waits until "second", queued behind it, has one.
async fn cancel_brings_second(s: &Setup, chat: ChatId) {
    let returned = s
        .service
        .answer_handover(chat, HandoverAnswer::Cancel)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(returned.text, "go on");
    s.wait_until("the next card", |s| {
        let second = s.queue(chat).first()?.text == "second";
        (second && s.chat(chat).status == ChatStatus::NeedsYou && card(s, chat).is_some())
            .then_some(())
    })
    .await;
    assert!(!queue_paused(s, chat));
}

/// As above, but the CLI ends during the summary, which fails the chat.
#[tokio::test(flavor = "multi_thread")]
async fn cancel_after_the_cli_ended_during_the_summary_lets_the_queue_go_on() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    s.service.send(chat, "second").await.unwrap();
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await
        .unwrap();
    let (claude, _) = got(&fake, |text| text.contains("structured handover")).await;
    claude.emit(AgentEvent::Exited { failure: None });
    idle(&s, chat, ChatStatus::Failed).await;
    cancel_brings_second(&s, chat).await;
}

/// The CLI doesn't start for the summary, and the user sends one more
/// message before the answer: the card forgets its summary with it.
#[tokio::test(flavor = "multi_thread")]
async fn cancel_after_a_summary_without_a_cli_and_a_newer_message_lets_the_queue_go_on() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    fake.missing.lock().unwrap().push(CLAUDE);
    let _ = s
        .service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await;
    s.wait_until("the failed summary", |s| card(s, chat)?.failed.map(|_| ()))
        .await;
    s.service.send(chat, "second").await.unwrap();
    cancel_brings_second(&s, chat).await;
}

/// The old agent's own turn at the card fails, without a summary: Cancel
/// with nothing behind the card leaves that failure, so the user can still
/// retry it. A message behind the card goes on.
#[tokio::test(flavor = "multi_thread")]
async fn cancel_keeps_a_failed_turn_unless_something_waits() {
    for second in [false, true] {
        let (s, fake) = with_models().await;
        let chat = long_chat(&s, &fake).await;
        s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
        s.service.send(chat, "go on").await.unwrap();
        idle(&s, chat, ChatStatus::NeedsYou).await;
        if second {
            s.service.send(chat, "second").await.unwrap();
        }
        // As that turn leaves it.
        s.store
            .write(move |ctx| {
                aitvaras_store::chats::set_status(ctx, chat, ChatStatus::Failed, None)
            })
            .await
            .unwrap();
        if second {
            cancel_brings_second(&s, chat).await;
            continue;
        }
        s.service
            .answer_handover(chat, HandoverAnswer::Cancel)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(s.chat(chat).status, ChatStatus::Failed);
    }
}

/// #489: a summary that couldn't even start gives the queue back as it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_summary_that_cant_start_leaves_the_queue_as_it_was() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    idle(&s, chat, ChatStatus::NeedsYou).await;
    its_project_is_deleted(&s, chat).await;
    let refused = s
        .service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(!queue_paused(&s, chat));
    assert!(card(&s, chat).unwrap().failed.is_some());
}

/// #494: a message another device kept for a chat whose project was deleted
/// isn't taken for the card, where it could never be sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_delivery_for_a_deleted_project_is_refused_before_the_card() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    its_project_is_deleted(&s, chat).await;
    let id = uuid::Uuid::from_u128(5);
    let refused = s.service.deliver(chat, id, "from the phone").await;
    assert!(
        matches!(
            refused,
            Err(ChatError::NotFound("project")
                | ChatError::Store(aitvaras_store::StoreError::NotFound("project")))
        ),
        "{refused:?}"
    );
    assert!(card(&s, chat).is_none());
    queue_empty(&s, chat).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_old_agent_again_after_a_stopped_summary_sends_the_message() {
    let (s, gated, chat) = lost_summary().await;
    s.service.set_agent(chat, CLAUDE, "m-1", "").await.unwrap();
    let (_, kind) = got(&gated.inner, |text| text == "go on").await;
    assert_eq!(kind, CLAUDE);
    queue_empty(&s, chat).await;
    assert!(!s.chat(chat).switch_pending());
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_after_a_stopped_summary_keeps_the_card_answerable() {
    let (s, _, chat) = lost_summary().await;
    s.service.resume(chat).await.unwrap();
    let card = s
        .store
        .read(|c| aitvaras_chat::handover_state(c, &s.chat(chat)))
        .unwrap()
        .unwrap()
        .card
        .unwrap();
    assert!(!card.summarizing, "{card:?}");
    let returned = s
        .service
        .answer_handover(chat, HandoverAnswer::Cancel)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(returned.text, "go on");
}

/// A newer message in a stopped chat whose card is up queues behind the
/// held one, which keeps the card.
#[tokio::test(flavor = "multi_thread")]
async fn a_newer_message_queues_behind_the_held_one() {
    let (s, gated, chat) = lost_summary().await;
    s.service.send(chat, "and the shed").await.unwrap();
    let queue: Vec<String> = s.queue(chat).into_iter().map(|q| q.text).collect();
    assert_eq!(queue, ["go on", "and the shed"]);
    let returned = s
        .service
        .answer_handover(chat, HandoverAnswer::Cancel)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(returned.text, "go on");
    // Still over budget: now it waits for the card.
    s.wait_until("the newer message's card", |s| {
        let card = card(s, chat)?;
        let queue = s.queue(chat);
        (queue.len() == 1 && card.queued == Some(queue[0].id) && queue[0].text == "and the shed")
            .then_some(())
    })
    .await;
    assert_eq!(s.chat(chat).status, ChatStatus::NeedsYou);
    assert_eq!(gated.inner.kinds.lock().unwrap().len(), 2, "nothing ran");
}

/// A restart during a turn with a switch pending: the turn's edits are
/// logged as the old agent's, which made them.
#[tokio::test(flavor = "multi_thread")]
async fn edits_recovered_after_a_restart_belong_to_the_agent_that_ran() {
    let (s, fake) = with_models().await;
    let (chat, claude) = chat_with_history(&s, &fake, "plan the garden").await;
    s.service.send(chat, "write it down").await.unwrap();
    wait_sent(&claude, 2).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    assert!(s.chat(chat).switch_pending());
    claude.emit(AgentEvent::ToolStarted {
        call: "edit".into(),
        name: "Write".into(),
        input: serde_json::json!({"file_path": "note.txt"}),
    });
    claude.emit(AgentEvent::ToolFinished {
        call: "edit".into(),
        status: aitvaras_agents::ToolStatus::Succeeded,
        output: serde_json::json!("saved"),
    });
    s.wait_until("the finished edit row", |s| {
        s.rows(chat)
            .iter()
            .any(|row| {
                matches!(
                    row,
                    aitvaras_agents::transcript::Row::Tool {
                        state: aitvaras_agents::transcript::ToolState::Succeeded,
                        ..
                    }
                )
            })
            .then_some(())
    })
    .await;
    // The app died: a new service recovers what the old one left.
    let recovery = aitvaras_chat::ChatService::new(
        s.store.clone(),
        s.engine.clone(),
        fake.clone(),
        s.dir.path().join("workspace"),
        s.inputs.clone(),
    );
    recovery.recover().await.unwrap();
    assert_eq!(s.chat(chat).status, ChatStatus::Stopped);
    let entries = s.entries();
    let edit = entries
        .iter()
        .find(|entry| entry.detail.as_deref() == Some("note.txt"))
        .unwrap();
    assert_eq!(edit.provenance.agent.as_deref(), Some("claude"));
    s.service.shutdown().await;
}

/// The user picks the old agent again while a Send applies the switch:
/// each message goes to the agent the chat says it runs on, and later
/// ones to the one picked last.
#[tokio::test(flavor = "multi_thread")]
async fn switching_back_while_the_switch_applies_keeps_the_old_agent() {
    let (s, fake) = with_models().await;
    let (chat, _) = chat_with_history(&s, &fake, "plan the garden").await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    let service = s.service.clone();
    let send = tokio::spawn(async move { service.send(chat, "next").await });
    tokio::task::yield_now().await;
    s.service.set_agent(chat, CLAUDE, "m-1", "").await.unwrap();
    send.await.unwrap().unwrap();
    let (agent, kind) = got(&fake, |text| text == "next").await;
    let ran = s.chat(chat).ran;
    assert_eq!(
        aitvaras_chat::agent_name(kind),
        ran,
        "it ran where the chat says it runs"
    );
    agent.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.service.send(chat, "again").await.unwrap();
    let (_, kind) = got(&fake, |text| text == "again").await;
    assert_eq!(kind, CLAUDE, "the agent picked last");
    assert_eq!(s.chat(chat).ran, "claude");
}

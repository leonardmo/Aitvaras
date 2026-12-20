//! Regressions from the review of #346: switching the agent mid-chat.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use aitvaras_agents::transcript::Row;
use aitvaras_agents::{AgentEvent, AgentKind, ModelInfo, Role, TurnOrigin, WakeReason};
use aitvaras_chat::HandoverAnswer;
use aitvaras_chat::handover::Choice;
use aitvaras_model::{ChatId, ProjectId};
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

async fn settle() {
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
}

/// A: a switch picked during a turn; the turn ends with nothing queued.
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
    settle().await;
    let shut = claude.shut_down.load(Ordering::SeqCst);
    eprintln!("PROBE A: old agent shut down after turn end = {shut}");
    // Is its event loop still alive? A native start would make the chat run.
    claude.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::Wakeup),
    });
    settle().await;
    eprintln!(
        "PROBE A: status after a native start = {:?}",
        s.chat(chat).status
    );
    assert!(
        shut,
        "the old agent stops when its turn ends with a switch waiting"
    );
}

/// B: the card is up; the user picks the old agent again instead of Cancel.
#[tokio::test(flavor = "multi_thread")]
async fn picking_the_old_agent_again_while_the_card_is_up() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    assert_eq!(s.chat(chat).status, ChatStatus::NeedsYou);
    s.service.set_agent(chat, CLAUDE, "m-1", "").await.unwrap();
    settle().await;
    let record = s.chat(chat);
    let state = s
        .store
        .read(|c| aitvaras_chat::handover_state(c, &s.chat(chat)))
        .unwrap();
    eprintln!(
        "PROBE B: status={:?} pending={} card={:?} queue={} launched={}",
        record.status,
        record.switch_pending(),
        state.as_ref().map(|s| s.card.is_some()),
        s.queue(chat).len(),
        fake.launched()
    );
    // Across a restart too.
    let fake2 = Arc::new(FakeLauncher::default());
    *fake2.models.lock().unwrap() = vec![model("m-1")];
    *fake2.version.lock().unwrap() = Some("1.0.0".into());
    let s = s.restart(fake2.clone()).await;
    settle().await;
    let record2 = s.chat(chat);
    eprintln!(
        "PROBE B: after restart status={:?} queue={} launched={}",
        record2.status,
        s.queue(chat).len(),
        fake2.launched()
    );
    assert!(
        record.status != ChatStatus::NeedsYou || state.is_some_and(|s| s.card.is_some()),
        "the chat waits for the user with nothing to answer"
    );
}

/// C1: Summarize, but the old agent's CLI doesn't start.
#[tokio::test(flavor = "multi_thread")]
async fn summary_whose_agent_does_not_launch() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    fake.missing.lock().unwrap().push(CLAUDE);
    let answered = s
        .service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await;
    eprintln!("PROBE C1: answer = {answered:?}");
    settle().await;
    let record = s.chat(chat);
    let card = s
        .store
        .read(|c| aitvaras_chat::handover_state(c, &s.chat(chat)))
        .unwrap()
        .unwrap()
        .card;
    eprintln!("PROBE C1: status={:?} card={card:?}", record.status);
    let card = card.unwrap();
    assert!(
        !card.summarizing,
        "a summary that never started isn't being written"
    );
}

/// C2: the app quits while the summary runs.
#[tokio::test(flavor = "multi_thread")]
async fn restart_during_the_summary() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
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
    settle().await;
    let record = s.chat(chat);
    let card = s
        .store
        .read(|c| aitvaras_chat::handover_state(c, &s.chat(chat)))
        .unwrap()
        .unwrap()
        .card;
    eprintln!(
        "PROBE C2: after restart status={:?} card={card:?}",
        record.status
    );
    assert_ne!(
        record.status,
        ChatStatus::Running,
        "no turn survives a restart"
    );
}

/// E: rows this version can't read sit before the watermark.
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
    let rows: Vec<Row> = s.rows(chat);
    eprintln!("PROBE E: rows = {}", rows.len());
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
    eprintln!("PROBE E: catch-up = {catch_up}");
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

/// Control for A: without a switch, a native start makes the chat run.
#[tokio::test(flavor = "multi_thread")]
async fn control_native_start_runs() {
    let (s, fake) = with_models().await;
    let (chat, claude) = chat_with_history(&s, &fake, "plan the garden").await;
    claude.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::Wakeup),
    });
    settle().await;
    eprintln!(
        "PROBE A0: status after a native start = {:?}",
        s.chat(chat).status
    );
    assert_eq!(s.chat(chat).status, ChatStatus::Running);
}

/// A2: the old agent set a wake-up; the switch was picked during its turn.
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
    settle().await;
    let due = s.store.now_ms() + 60_000;
    s.clock.set_ms(due);
    let fired = s.service.fire_due_triggers().await;
    eprintln!(
        "PROBE A2: fired at due = {fired}, launched = {}, old shut down = {}",
        fake.launched(),
        claude.shut_down.load(Ordering::SeqCst)
    );
    assert_eq!(
        fired, 1,
        "the core fires the old agent's wake-up on the new one"
    );
}

/// A3: the same, but the switch was picked while the chat was idle.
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
    settle().await;
    let due = s.store.now_ms() + 60_000;
    s.clock.set_ms(due);
    let fired = s.service.fire_due_triggers().await;
    eprintln!(
        "PROBE A3: fired at due = {fired}, launched = {}, old shut down = {}",
        fake.launched(),
        claude.shut_down.load(Ordering::SeqCst)
    );
    assert_eq!(fired, 1);
}

/// F2: a command sent alone with an over-budget switch pending.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_alone_never_raises_the_card() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    let sent = s.service.send(chat, "/usage").await.unwrap();
    eprintln!(
        "PROBE F2: sent = {sent:?} status = {:?}",
        s.chat(chat).status
    );
    assert_ne!(
        s.chat(chat).status,
        ChatStatus::NeedsYou,
        "a command alone never raises the card"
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

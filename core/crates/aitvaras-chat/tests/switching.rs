//! Switching the agent in a running chat (#282; chat.md "Switching the
//! agent"): the catch-up handover, kept sessions, the over-budget card and
//! the failure paths, with scripted agents and the real store.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use aitvaras_agents::transcript::{Handover, Marker, Row};
use aitvaras_agents::{AgentEvent, AgentKind, ModelInfo, Role, SessionStart, TurnOutcome};
use aitvaras_chat::handover::Choice;
use aitvaras_chat::{ChatError, HandoverAnswer, Sent};
use aitvaras_model::{ChatId, Mode, ProjectId};
use aitvaras_store::backends;
use aitvaras_store::chats::ChatStatus;
use aitvaras_testkit::agent::turn_ended;
use common::{FakeAgent, FakeLauncher, Setup, WINDOW, poll, setup, wait_sent, watched};

const CLAUDE: AgentKind = AgentKind::Claude;
const CODEX: AgentKind = AgentKind::Codex;
const PI: AgentKind = AgentKind::Pi;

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
    for kind in [CLAUDE, CODEX, PI] {
        s.service.refresh_models(kind, false).await.unwrap();
    }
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

/// A chat on Claude Code that answered once and is idle, with native
/// session `native-1`.
async fn chat_with_history(
    s: &Setup,
    fake: &FakeLauncher,
    first: &str,
) -> (ChatId, Arc<FakeAgent>) {
    chat_on(s, fake, CLAUDE, first).await
}

async fn chat_on(
    s: &Setup,
    fake: &FakeLauncher,
    kind: AgentKind,
    first: &str,
) -> (ChatId, Arc<FakeAgent>) {
    let chat = s
        .service
        .start_chat(ProjectId::GENERAL, kind, first)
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

/// Waits for the `n`th launch. Polls: a launch alone changes nothing in
/// the store.
async fn next_agent(_s: &Setup, fake: &FakeLauncher, n: usize) -> Arc<FakeAgent> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while fake.launched() < n {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for launch {n}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(fake.launched(), n, "more launches than expected");
    fake.latest()
}

fn caught_up(s: &Setup, chat: ChatId) -> Vec<(usize, u64, Handover, String)> {
    // Rows this version can't read (a garbage test) count as nothing.
    s.store
        .read(|c| aitvaras_store::chats::range(c, chat, 1, u64::MAX >> 2))
        .unwrap()
        .into_iter()
        .map(|row| {
            serde_json::from_str::<Row>(&row.json)
                .unwrap_or(Row::Marker(Marker::Notice(String::new())))
        })
        .enumerate()
        .filter_map(|(index, row)| match row {
            Row::Marker(Marker::CaughtUp {
                count, how, text, ..
            }) => Some((index, count, how, text)),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn switching_catches_up_the_new_agent_and_back_resumes_the_old_one() {
    let (s, fake) = with_models().await;
    let (chat, claude) = chat_with_history(&s, &fake, "plan the garden").await;

    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    let record = s.chat(chat);
    assert_eq!(
        (record.agent.as_str(), record.ran.as_str()),
        ("codex", "claude")
    );
    assert!(record.switch_pending());
    assert!(
        claude.shut_down.load(Ordering::SeqCst),
        "an idle chat's old agent stops at once"
    );
    let state = s
        .store
        .read(|c| aitvaras_chat::handover_state(c, &s.chat(chat)))
        .unwrap()
        .unwrap();
    assert_eq!(
        (state.from.kind, state.to.kind, state.messages),
        (CLAUDE, CODEX, 2)
    );
    assert!(!state.over_budget && state.card.is_none());

    let rows_before = s.chat(chat).rows;
    s.service.send(chat, "next step").await.unwrap();
    let codex = next_agent(&s, &fake, 2).await;
    assert_eq!(fake.kinds.lock().unwrap().last(), Some(&CODEX));
    assert_eq!(fake.starts.lock().unwrap()[1], SessionStart::New);
    assert_eq!(wait_sent(&codex, 1).await, ["next step"]);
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
    // The whole transcript is in the chat's folder, named in the handover.
    let named = catch_up
        .split_whitespace()
        .find(|word| word.ends_with("transcript.md:"))
        .unwrap()
        .trim_end_matches(':')
        .to_owned();
    let written = std::fs::read_to_string(&named).unwrap();
    assert!(written.contains("plan the garden") && written.contains("Start with the beds"));

    // The "Caught up" line sits right above the message it went with.
    let rows = s.rows(chat);
    let lines = caught_up(&s, chat);
    assert_eq!(lines.len(), 1);
    let (index, count, how, text) = lines[0].clone();
    assert_eq!((count, how), (2, Handover::Full));
    assert!(catch_up.ends_with(&text), "the exact text that went out");
    assert!(matches!(&rows[index + 1], Row::User { text, .. } if text == "next step"));

    let record = s.chat(chat);
    assert_eq!(record.ran, "codex");
    let parked = s
        .store
        .read(|c| backends::parked_one(c, chat, "claude"))
        .unwrap()
        .unwrap();
    assert_eq!(parked.session.as_deref(), Some("native-1"));
    assert_eq!(parked.seen, rows_before);

    codex.emit(AgentEvent::SessionStarted {
        session: "native-2".into(),
    });
    answer(&codex, "c1", "Beds are dug.");
    codex.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    let sessions = s
        .store
        .read(|c| aitvaras_chat::backend_sessions(c, &s.chat(chat)))
        .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        (sessions[0].backend.kind, sessions[0].new_messages),
        (CLAUDE, 2)
    );

    // Back to Claude Code: its own session, and only what it missed.
    s.service.set_agent(chat, CLAUDE, "m-1", "").await.unwrap();
    s.service.send(chat, "and now?").await.unwrap();
    let back = next_agent(&s, &fake, 3).await;
    assert_eq!(
        fake.starts.lock().unwrap()[2],
        SessionStart::Resume {
            session: "native-1".into()
        }
    );
    wait_sent(&back, 1).await;
    let catch_up = back.catch_ups()[0].clone().unwrap();
    assert!(
        catch_up.contains("next step") && catch_up.contains("Beds are dug."),
        "{catch_up}"
    );
    assert!(
        !catch_up.contains("plan the garden"),
        "it saw that: {catch_up}"
    );
    assert_eq!(caught_up(&s, chat).last().unwrap().1, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_switch_during_a_turn_applies_at_the_next_message() {
    let (s, fake) = with_models().await;
    let chat = s
        .service
        .start_chat(ProjectId::GENERAL, CLAUDE, "plan the garden")
        .await
        .unwrap();
    let claude = next_agent(&s, &fake, 1).await;
    wait_sent(&claude, 1).await;

    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    assert!(
        !claude.shut_down.load(Ordering::SeqCst),
        "the turn finishes"
    );
    let queued = s.service.send(chat, "then the shed").await.unwrap();
    assert!(matches!(queued, Sent::Queued(_)));
    answer(&claude, "a1", "Beds first.");
    claude.end_turn();

    let codex = next_agent(&s, &fake, 2).await;
    assert_eq!(wait_sent(&codex, 1).await, ["then the shed"]);
    let catch_up = codex.catch_ups()[0].clone().unwrap();
    assert!(catch_up.contains("Beds first."), "{catch_up}");
    assert_eq!(fake.kinds.lock().unwrap().as_slice(), [CLAUDE, CODEX]);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_sends_at_once_switch_once() {
    let (s, fake) = with_models().await;
    let (chat, _) = chat_with_history(&s, &fake, "plan the garden").await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();

    let (a, b) = tokio::join!(s.service.send(chat, "one"), s.service.send(chat, "two"));
    a.unwrap();
    b.unwrap();
    let codex = next_agent(&s, &fake, 2).await;
    wait_sent(&codex, 1).await;
    assert!(codex.catch_ups()[0].is_some());
    codex.end_turn();
    wait_sent(&codex, 2).await;
    assert_eq!(codex.catch_ups()[1], None, "the catch-up went once");
    assert_eq!(fake.launched(), 2, "one switch");
    assert_eq!(caught_up(&s, chat).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_catch_up_the_provider_never_acknowledged_goes_again() {
    let (s, fake) = with_models().await;
    let (chat, _) = chat_with_history(&s, &fake, "plan the garden").await;
    fake.no_ack.store(true, Ordering::SeqCst);
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();

    s.service.send(chat, "one").await.unwrap();
    let codex = next_agent(&s, &fake, 2).await;
    wait_sent(&codex, 1).await;
    let first = codex.catch_ups()[0].clone().unwrap();
    codex.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    assert!(
        s.store
            .read(|c| aitvaras_store::moves::catch_up(c, chat))
            .unwrap()
            .is_some(),
        "no acknowledgment: not delivered"
    );

    codex.no_ack.store(false, Ordering::SeqCst);
    s.service.send(chat, "two").await.unwrap();
    wait_sent(&codex, 2).await;
    assert_eq!(codex.catch_ups()[1].as_deref(), Some(first.as_str()));
    codex.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.service.send(chat, "three").await.unwrap();
    wait_sent(&codex, 3).await;
    assert_eq!(codex.catch_ups()[2], None, "acknowledged once");
}

/// A chat whose history is far over a 2,000-token window's budget.
async fn long_chat(s: &Setup, fake: &FakeLauncher) -> ChatId {
    long_chat_on(s, fake, CLAUDE).await
}

async fn long_chat_on(s: &Setup, fake: &FakeLauncher, kind: AgentKind) -> ChatId {
    let (chat, claude) = chat_on(s, fake, kind, "The task: a long garden plan.").await;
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
        .write(|ctx| {
            for agent in ["claude", "codex", "pi"] {
                backends::save_window(ctx, agent, "m-1", 2_000)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    chat
}

/// No turn runs at the card, so the user can lift the restriction there.
#[tokio::test(flavor = "multi_thread")]
async fn a_restriction_is_lifted_at_the_handover_card() {
    use aitvaras_store::restricted;
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    assert_eq!(s.chat(chat).status, ChatStatus::NeedsYou);
    s.store
        .write(move |ctx| restricted::restrict(ctx, chat))
        .await
        .unwrap();
    s.service.lift_restriction(chat).await.unwrap();
    assert!(!s.chat(chat).mark.restricted);
    assert_eq!(s.chat(chat).status, ChatStatus::NeedsYou);
}

#[tokio::test(flavor = "multi_thread")]
async fn over_budget_waits_for_the_card_then_shortens() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();

    let sent = s.service.send(chat, "go on").await.unwrap();
    assert!(matches!(sent, Sent::Queued(_)), "it waits");
    assert_eq!(s.chat(chat).status, ChatStatus::NeedsYou);
    assert_eq!(fake.launched(), 1, "nothing went to Codex");
    let state = s
        .store
        .read(|c| aitvaras_chat::handover_state(c, &s.chat(chat)))
        .unwrap()
        .unwrap();
    assert!(state.over_budget && !state.everything);
    assert_eq!(state.budget, 500);
    let card = state.card.unwrap();
    assert_eq!((card.summarize_blocked, card.summarizing), (None, false));

    // Send everything doesn't fit the window.
    assert!(matches!(
        s.service
            .answer_handover(chat, HandoverAnswer::Send(Choice::Everything))
            .await,
        Err(ChatError::Invalid(_))
    ));
    // A second message waits behind the first.
    assert!(matches!(
        s.service.send(chat, "and this").await.unwrap(),
        Sent::Queued(_)
    ));

    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Shorten))
        .await
        .unwrap();
    let codex = next_agent(&s, &fake, 2).await;
    assert_eq!(wait_sent(&codex, 1).await, ["go on"]);
    let catch_up = codex.catch_ups()[0].clone().unwrap();
    assert!(
        catch_up.contains("The task: a long garden plan."),
        "{catch_up}"
    );
    assert!(catch_up.contains("left out, full text in"), "{catch_up}");
    assert!(aitvaras_chat::handover::tokens(&catch_up) <= 500 + 100);
    assert_eq!(caught_up(&s, chat)[0].2, Handover::Shortened);
    codex.end_turn();
    assert_eq!(wait_sent(&codex, 2).await[1], "and this");
}

/// Full access chosen while the card is open (#407) has no turn to wait
/// for, and the held message was sent in the old mode: the choice is
/// refused with the reason, so no composer promises it, and the message
/// runs in the old mode. Other modes switch as in an idle chat.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_isnt_chosen_while_the_card_is_open() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    let before = s.chat(chat).mode;
    assert_ne!(before, Mode::FullAccess);
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    assert_eq!(s.chat(chat).status, ChatStatus::NeedsYou);

    let refused = s.service.set_mode(chat, Mode::FullAccess).await;
    let Err(ChatError::Invalid(reason)) = refused else {
        panic!("{refused:?}");
    };
    assert!(reason.contains("Answer the card first"), "{reason}");
    let record = s.chat(chat);
    assert_eq!(record.mode, before);

    // Ask or Auto moves no sandbox: it applies at once, card or not.
    let other = if before == Mode::Ask {
        Mode::Auto
    } else {
        Mode::Ask
    };
    s.service.set_mode(chat, other).await.unwrap();
    let record = s.chat(chat);
    assert_eq!(record.mode, other);

    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Shorten))
        .await
        .unwrap();
    let codex = next_agent(&s, &fake, 2).await;
    assert_eq!(wait_sent(&codex, 1).await, ["go on"]);
    let record = s.chat(chat);
    assert_eq!(record.mode, other);
    assert!(record.sandboxed());

    // During the turn it counts at once, as in any chat.
    s.service.set_mode(chat, Mode::FullAccess).await.unwrap();
    assert_eq!(s.chat(chat).mode, Mode::FullAccess);
}

/// The same between Pi and another agent, although Pi's Full access stays
/// in the sandbox: a message sent in Ask never runs without questions, nor
/// outside the sandbox.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_never_reaches_a_message_held_between_pi_and_another_agent() {
    for (from, to) in [(PI, CLAUDE), (PI, CODEX), (CLAUDE, PI)] {
        let (s, fake) = with_models().await;
        let chat = long_chat_on(&s, &fake, from).await;
        s.service.set_mode(chat, Mode::Ask).await.unwrap();
        s.service.set_agent(chat, to, "m-1", "").await.unwrap();
        s.service.send(chat, "go on").await.unwrap();
        assert_eq!(s.chat(chat).status, ChatStatus::NeedsYou, "{from:?}");

        let refused = s.service.set_mode(chat, Mode::FullAccess).await;
        assert!(
            matches!(&refused, Err(ChatError::Invalid(reason)) if reason.contains("Answer the card")),
            "{from:?} to {to:?}: {refused:?}"
        );
        let card = HandoverAnswer::Send(Choice::Shorten);
        s.service.answer_handover(chat, card).await.unwrap();
        let next = next_agent(&s, &fake, 2).await;
        assert_eq!(wait_sent(&next, 1).await, ["go on"]);
        let mode = *fake.modes.lock().unwrap().last().unwrap();
        assert!(mode.sandboxed() && mode.mode == Mode::Ask, "{mode:?}");
    }
}

/// While the old agent writes the summary a turn runs, but the held message
/// comes right after it: Full access chosen then would start with a message
/// sent in the old mode, so it is refused as at the card itself.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_isnt_chosen_while_the_summary_is_written() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    let before = s.chat(chat).mode;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await
        .unwrap();
    s.wait_until("the summary turn", |s| {
        (s.chat(chat).status == ChatStatus::Running).then_some(())
    })
    .await;

    let refused = s.service.set_mode(chat, Mode::FullAccess).await;
    assert!(matches!(refused, Err(ChatError::Invalid(_))), "{refused:?}");
    let record = s.chat(chat);
    assert_eq!(record.mode, before);
}

/// The held message is deleted from the queue, its card stays open: Full
/// access is refused until the card is answered, and chosen freely after,
/// when nothing waits any more.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_is_free_again_once_a_card_without_its_message_is_answered() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    let held = s.queue(chat)[0].id;
    s.service.delete_queued(chat, held).await.unwrap();

    let refused = s.service.set_mode(chat, Mode::FullAccess).await;
    assert!(matches!(refused, Err(ChatError::Invalid(_))), "{refused:?}");

    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Shorten))
        .await
        .unwrap();
    idle(&s, chat, ChatStatus::Idle).await;
    assert!(s.queue(chat).is_empty());
    s.service.set_mode(chat, Mode::FullAccess).await.unwrap();
    let record = s.chat(chat);
    assert_eq!(record.mode, Mode::FullAccess);
}

/// A second message queued behind the card was sent in the old mode too:
/// with the held one deleted, it doesn't start outside the sandbox either.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_isnt_chosen_for_a_message_queued_behind_the_card() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "first").await.unwrap();
    s.service.send(chat, "second").await.unwrap();
    let held = s.queue(chat)[0].id;
    s.service.delete_queued(chat, held).await.unwrap();
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await
        .unwrap();
    s.wait_until("the card's answer", |s| {
        (s.chat(chat).status != ChatStatus::NeedsYou).then_some(())
    })
    .await;
    assert_eq!(s.queue(chat).len(), 1, "\"second\" waits for the summary");
    let refused = s.service.set_mode(chat, Mode::FullAccess).await;
    assert!(matches!(refused, Err(ChatError::Invalid(_))), "{refused:?}");
    assert!(s.chat(chat).sandboxed());
}

/// Leaving Full access while the card is open applies before the held message runs: that one starts sandboxed.
#[tokio::test(flavor = "multi_thread")]
async fn leaving_full_access_while_the_card_is_open_applies_to_the_held_message() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_mode(chat, Mode::FullAccess).await.unwrap();
    assert!(!s.chat(chat).sandboxed());
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    assert_eq!(s.chat(chat).status, ChatStatus::NeedsYou);

    s.service.set_mode(chat, Mode::Ask).await.unwrap();
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Shorten))
        .await
        .unwrap();
    let codex = next_agent(&s, &fake, 2).await;
    assert_eq!(wait_sent(&codex, 1).await, ["go on"]);
    let record = s.chat(chat);
    assert_eq!(record.mode, Mode::Ask);
    assert!(record.sandboxed());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_gives_the_message_back() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    let back = s
        .service
        .answer_handover(chat, HandoverAnswer::Cancel)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(back.text, "go on");
    assert!(s.queue(chat).is_empty());
    let record = s.chat(chat);
    assert_eq!(record.status, ChatStatus::Idle);
    assert!(record.switch_pending(), "the switch still waits");
    // A second answer finds nothing.
    assert!(matches!(
        s.service
            .answer_handover(chat, HandoverAnswer::Cancel)
            .await,
        Err(ChatError::NotFound(_))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn summarize_runs_on_the_old_agent_then_the_message_goes() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();

    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await
        .unwrap();
    let claude = next_agent(&s, &fake, 2).await;
    assert_eq!(fake.kinds.lock().unwrap().last(), Some(&CLAUDE));
    assert_eq!(
        fake.starts.lock().unwrap()[1],
        SessionStart::Resume {
            session: "native-1".into()
        }
    );
    let prompt = wait_sent(&claude, 1).await[0].clone();
    assert!(prompt.contains("structured handover"), "{prompt}");
    answer(&claude, "s1", "SUMMARY: beds dug, shed open.");
    claude.end_turn();

    let codex = next_agent(&s, &fake, 3).await;
    assert_eq!(wait_sent(&codex, 1).await, ["go on"]);
    let catch_up = codex.catch_ups()[0].clone().unwrap();
    assert!(
        catch_up.contains("Claude Code summarized the chat"),
        "{catch_up}"
    );
    assert!(
        catch_up.contains("SUMMARY: beds dug, shed open."),
        "{catch_up}"
    );
    assert_eq!(
        caught_up(&s, chat)[0].2,
        Handover::Summarized("Claude Code".into())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_summary_brings_the_card_back() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await
        .unwrap();
    let claude = next_agent(&s, &fake, 2).await;
    wait_sent(&claude, 1).await;
    claude.emit(turn_ended(TurnOutcome::Interrupted));
    idle(&s, chat, ChatStatus::NeedsYou).await;
    let card = s
        .store
        .read(|c| aitvaras_chat::handover_state(c, &s.chat(chat)))
        .unwrap()
        .unwrap()
        .card
        .unwrap();
    assert!(!card.summarizing);
    assert_eq!(card.failed.as_deref(), Some("The summary was stopped."));
    assert_eq!(fake.launched(), 2, "nothing went to Codex");
    // Shorten still sends it.
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Shorten))
        .await
        .unwrap();
    let codex = next_agent(&s, &fake, 3).await;
    assert_eq!(wait_sent(&codex, 1).await, ["go on"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn at_the_usage_limit_continue_with_is_the_same_switch_without_a_summary() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    let claude = fake.latest();
    s.service.send(chat, "more").await.unwrap();
    wait_sent(&claude, 8).await;
    claude.emit(turn_ended(TurnOutcome::UsageLimit {
        resets_at: None,
        limit: None,
    }));
    idle(&s, chat, ChatStatus::Stopped).await;
    let seq = s.chat(chat).rows;

    s.service.continue_with(chat, seq, CODEX).await.unwrap();
    idle(&s, chat, ChatStatus::NeedsYou).await;
    let card = s
        .store
        .read(|c| aitvaras_chat::handover_state(c, &s.chat(chat)))
        .unwrap()
        .unwrap()
        .card
        .unwrap();
    assert_eq!(
        card.summarize_blocked.as_deref(),
        Some("Claude Code is at its usage limit")
    );
    assert!(matches!(
        s.service
            .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
            .await,
        Err(ChatError::Invalid(_))
    ));
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Shorten))
        .await
        .unwrap();
    let codex = next_agent(&s, &fake, 2).await;
    assert_eq!(wait_sent(&codex, 1).await, [aitvaras_chat::CONTINUE_TEXT]);
    assert_eq!(s.chat(chat).agent, "codex");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_cli_fails_the_turn_and_keeps_the_switch() {
    let (s, fake) = with_models().await;
    let (chat, _) = chat_with_history(&s, &fake, "plan the garden").await;
    fake.missing.lock().unwrap().push(CODEX);
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "one").await.unwrap();
    idle(&s, chat, ChatStatus::Failed).await;
    let record = s.chat(chat);
    assert_eq!(
        (record.agent.as_str(), record.ran.as_str()),
        ("codex", "codex")
    );
    assert!(
        s.store
            .read(|c| aitvaras_store::moves::catch_up(c, chat))
            .unwrap()
            .is_some(),
        "the catch-up waits for a turn that gets through"
    );

    fake.missing.lock().unwrap().clear();
    s.service.send(chat, "two").await.unwrap();
    let codex = next_agent(&s, &fake, 2).await;
    wait_sent(&codex, 1).await;
    let catch_up = codex.catch_ups()[0].clone().unwrap();
    assert!(catch_up.contains("plan the garden"), "{catch_up}");
}

#[tokio::test(flavor = "multi_thread")]
async fn garbage_rows_are_skipped_and_nothing_missed_sends_nothing() {
    let (s, fake) = with_models().await;
    let (chat, _) = chat_with_history(&s, &fake, "plan the garden").await;
    s.store
        .write(move |ctx| {
            ctx.conn()
                .execute(
                    "UPDATE transcript SET row = '{not json' WHERE chat = ?1 AND seq = 1",
                    [chat.as_bytes().as_slice()],
                )
                .map_err(Into::into)
                .map(|_| ())
        })
        .await
        .unwrap();
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "one").await.unwrap();
    let codex = next_agent(&s, &fake, 2).await;
    wait_sent(&codex, 1).await;
    let catch_up = codex.catch_ups()[0].clone().unwrap();
    assert!(!catch_up.contains("plan the garden"));
    assert!(catch_up.contains("Start with the beds"), "{catch_up}");
    codex.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;

    // Claude then Codex again before a Send leaves no switch: Codex
    // resumes its own session and missed nothing.
    s.service.set_agent(chat, CLAUDE, "m-1", "").await.unwrap();
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    assert!(!s.chat(chat).switch_pending());
    s.service.send(chat, "two").await.unwrap();
    let again = next_agent(&s, &fake, 3).await;
    wait_sent(&again, 1).await;
    assert_eq!(again.catch_ups()[0], None);
    assert_eq!(caught_up(&s, chat).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_the_new_cli_doesnt_list_is_refused() {
    let (s, fake) = with_models().await;
    let (chat, _) = chat_with_history(&s, &fake, "plan the garden").await;
    assert!(s.service.set_agent(chat, CODEX, "-x", "").await.is_err());
    assert!(s.service.set_agent(chat, CODEX, "gone", "").await.is_err());
    assert!(!s.chat(chat).switch_pending());
}

/// #344: two accounts of one CLI are two backends. Switching between them
/// is a handover, each keeps its own session, and a removed one runs
/// nothing more while its chat stays readable.
#[tokio::test(flavor = "multi_thread")]
async fn two_accounts_of_one_agent_keep_their_own_sessions() {
    use aitvaras_chat::Backend;
    use aitvaras_store::accounts;
    let (s, fake) = with_models().await;
    s.store
        .write(|ctx| {
            accounts::add(ctx, "claude", "", "unused")?;
            accounts::add(ctx, "claude", "Work", "b2")
        })
        .await
        .unwrap();
    let work = Backend::parse("claude@b2").unwrap();
    s.service.refresh_models(work.clone(), false).await.unwrap();
    let (chat, _) = chat_with_history(&s, &fake, "plan the garden").await;

    s.service
        .set_agent(chat, work.clone(), "m-1", "")
        .await
        .unwrap();
    assert!(s.chat(chat).switch_pending());
    s.service.send(chat, "next step").await.unwrap();
    let second = next_agent(&s, &fake, 2).await;
    wait_sent(&second, 1).await;
    // Another account can't resume the first one's session.
    assert_eq!(fake.starts.lock().unwrap()[1], SessionStart::New);
    assert_eq!(
        *fake.accounts.lock().unwrap(),
        [None, Some("b2".to_owned())]
    );
    // Named, or it would read "from Claude Code to Claude Code".
    let caught_up = second.catch_ups()[0].clone().unwrap();
    assert!(
        caught_up.contains("switched from Claude Code to Claude Code (Work)"),
        "{caught_up}"
    );
    assert_eq!(s.chat(chat).ran, "claude@b2");
    second.emit(AgentEvent::SessionStarted {
        session: "native-2".into(),
    });
    answer(&second, "a2", "Then the path.");
    second.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;

    // Back on the first account, its own session resumes.
    s.service.set_agent(chat, CLAUDE, "m-1", "").await.unwrap();
    s.service.send(chat, "and then?").await.unwrap();
    let third = next_agent(&s, &fake, 3).await;
    wait_sent(&third, 1).await;
    assert_eq!(
        fake.starts.lock().unwrap()[2],
        SessionStart::Resume {
            session: "native-1".into()
        }
    );
    assert_eq!(fake.accounts.lock().unwrap()[2], None);
    third.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;

    // Removed: no switch to it, no new chat on it, and nothing launches.
    s.store
        .write(|ctx| accounts::remove(ctx, "claude@b2"))
        .await
        .unwrap();
    assert!(
        s.service
            .set_agent(chat, work.clone(), "m-1", "")
            .await
            .is_err()
    );
    assert!(
        s.service
            .start_chat(ProjectId::GENERAL, work, "hello")
            .await
            .is_err()
    );
    let never = Backend::parse("claude@zz").unwrap();
    assert!(
        s.service
            .start_chat(ProjectId::GENERAL, never, "hello")
            .await
            .is_err()
    );
    assert_eq!(fake.launched(), 3);
    s.store
        .write(|ctx| accounts::remove(ctx, "claude"))
        .await
        .unwrap();
    let _ = s.service.send(chat, "still there?").await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(fake.launched(), 3, "a removed account never launches");
    assert!(s.rows(chat).len() > 4, "its transcript stays");
}

/// A chat in Full access whose agent is alive outside the sandbox while a
/// message waits for the handover card: the switch and the message both
/// came during its last turn.
async fn card_with_an_agent_outside(s: &Setup, fake: &FakeLauncher) -> (ChatId, Arc<FakeAgent>) {
    let chat = long_chat(s, fake).await;
    s.service.set_mode(chat, Mode::FullAccess).await.unwrap();
    s.service.send(chat, "outside").await.unwrap();
    let outside = next_agent(s, fake, 2).await;
    wait_sent(&outside, 1).await;
    assert!(!s.chat(chat).sandboxed());
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    outside.end_turn();
    idle(s, chat, ChatStatus::NeedsYou).await;
    assert!(!outside.shut_down.load(Ordering::SeqCst), "still alive");
    (chat, outside)
}

async fn shut_down(agent: &FakeAgent) -> bool {
    // The shutdown is no store change, so `wait_until` could miss it.
    for _ in 0..500 {
        if agent.shut_down.load(Ordering::SeqCst) {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    false
}

/// Sweeps until it ended the agent. The sweep skips a chat whose send is
/// still returning, and the card shows just before that, so the first one
/// may come too early. The app sweeps again too.
async fn swept(s: &Setup, agent: &FakeAgent) -> bool {
    for _ in 0..500 {
        s.service.end_full_access_sweep().await;
        if agent.shut_down.load(Ordering::SeqCst) {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    false
}

/// Whether the agent ends within a moment: for a turn that must go on.
async fn shut_down_soon(agent: &FakeAgent) -> bool {
    for _ in 0..30 {
        if agent.shut_down.load(Ordering::SeqCst) {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    false
}

/// #412: leaving Full access at the card applies at once, as in an idle
/// chat: the agent outside the sandbox ends, the card and its message stay.
#[tokio::test(flavor = "multi_thread")]
async fn leaving_full_access_at_the_card_ends_the_agent_outside_at_once() {
    let (s, fake) = with_models().await;
    let (chat, outside) = card_with_an_agent_outside(&s, &fake).await;
    s.service.set_mode(chat, Mode::Ask).await.unwrap();

    assert!(outside.shut_down.load(Ordering::SeqCst), "it ended first");
    let record = s.chat(chat);
    assert_eq!(record.mode, Mode::Ask);
    assert_eq!(record.status, ChatStatus::NeedsYou, "the card stays");
    assert_eq!(s.queue(chat).len(), 1, "and its message");
    assert_eq!(fake.launched(), 2, "nothing starts in its place");
}

/// The agent asks the user to approve a plan, which makes the chat wait.
async fn asks(s: &Setup, chat: ChatId, agent: &FakeAgent) -> String {
    use aitvaras_agents::{RequestId, RequestKind};
    agent.emit(AgentEvent::Request {
        id: RequestId("plan".into()),
        call: None,
        kind: RequestKind::Plan {
            text: "Tidy up.".into(),
        },
    });
    s.wait_until("the request's row", |s| {
        s.rows(chat)
            .iter()
            .any(|row| matches!(row, Row::Card { .. }))
            .then_some(())
    })
    .await;
    idle(s, chat, ChatStatus::NeedsYou).await;
    "plan".into()
}

/// Review of #412: a turn the old agent started itself at the card, inside
/// its Full access time, is a running turn, also while it waits for the
/// user. The sweep leaves it alone when the time runs out: its question
/// can still be answered, and its agent goes when the turn does.
#[tokio::test(flavor = "multi_thread")]
async fn an_own_turn_that_asks_at_the_card_goes_on_when_full_access_ends() {
    use aitvaras_agents::{TurnOrigin, WakeReason};
    let (s, fake) = with_models().await;
    let (chat, outside) = card_with_an_agent_outside(&s, &fake).await;
    outside.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
    });
    let request = asks(&s, chat, &outside).await;

    s.clock.advance_ms(61 * 60_000);
    s.service.end_full_access_sweep().await;
    assert!(!shut_down_soon(&outside).await, "its turn goes on");
    assert_eq!(s.service.sandbox(&s.chat(chat)), (false, Some(true)));
    // A second own start inside that turn doesn't end it either.
    outside.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
    });
    assert!(!shut_down_soon(&outside).await, "its turn goes on");
    s.service
        .answer_plan(chat, &request, true, None)
        .await
        .unwrap();
}

/// Review of #412: leaving Full access while an own turn at the card asks
/// the user spares that turn, as any turn: the agent stays until it has
/// ended.
#[tokio::test(flavor = "multi_thread")]
async fn leaving_full_access_during_an_own_turn_at_the_card_spares_it() {
    use aitvaras_agents::{TurnOrigin, WakeReason};
    let (s, fake) = with_models().await;
    let (chat, outside) = card_with_an_agent_outside(&s, &fake).await;
    outside.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
    });
    let request = asks(&s, chat, &outside).await;

    s.service.set_mode(chat, Mode::Ask).await.unwrap();
    assert!(!shut_down_soon(&outside).await, "its turn goes on");
    assert_eq!(s.chat(chat).mode, Mode::Ask);

    s.service
        .answer_plan(chat, &request, true, None)
        .await
        .unwrap();
    outside.end_turn();
    assert!(shut_down(&outside).await, "the agent outside ends");
    assert!(s.chat(chat).sandboxed());
}

/// Review of #412: a turn that waits for the user without a handover card
/// is a running turn; the sweep doesn't end its agent. The same holds
/// while the summary for a card is written.
#[tokio::test(flavor = "multi_thread")]
async fn the_sweep_spares_a_turn_that_waits_for_the_user() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_mode(chat, Mode::FullAccess).await.unwrap();
    s.service.send(chat, "outside").await.unwrap();
    let outside = next_agent(&s, &fake, 2).await;
    wait_sent(&outside, 1).await;
    asks(&s, chat, &outside).await;
    s.clock.advance_ms(61 * 60_000);
    s.service.end_full_access_sweep().await;
    assert!(!shut_down_soon(&outside).await, "no card: its turn goes on");
    assert_eq!(s.service.sandbox(&s.chat(chat)), (false, Some(true)));

    let (s, fake) = with_models().await;
    let (chat, outside) = card_with_an_agent_outside(&s, &fake).await;
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await
        .unwrap();
    wait_sent(&outside, 2).await;
    asks(&s, chat, &outside).await;
    s.clock.advance_ms(61 * 60_000);
    s.service.end_full_access_sweep().await;
    assert!(!shut_down_soon(&outside).await, "the summary goes on");
    assert_eq!(s.service.sandbox(&s.chat(chat)), (false, Some(true)));
}

/// #412: Full access ran out while the card was open. The old agent's own
/// turn doesn't run outside the sandbox, as in an idle chat.
#[tokio::test(flavor = "multi_thread")]
async fn an_own_turn_at_the_card_doesnt_run_in_ended_full_access() {
    use aitvaras_agents::{TurnOrigin, WakeReason};
    let (s, fake) = with_models().await;
    let (chat, outside) = card_with_an_agent_outside(&s, &fake).await;
    s.clock.advance_ms(61 * 60_000);

    outside.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
    });
    assert!(shut_down(&outside).await, "the agent outside ends");
    let record = s.chat(chat);
    assert!(record.sandboxed());
    assert_eq!(record.full_access_until_ms, None);
    assert_eq!(record.status, ChatStatus::NeedsYou, "the card stays");
    assert_eq!(s.queue(chat).len(), 1, "and its message");
    assert_eq!(fake.launched(), 2, "nothing starts in its place");
}

/// #412: the sweep ends Full access whose time is over at the open card
/// too, and with it the agent outside the sandbox. The card and its
/// message stay, and the message then runs inside.
#[tokio::test(flavor = "multi_thread")]
async fn the_sweep_ends_full_access_at_the_card() {
    let (s, fake) = with_models().await;
    let (chat, outside) = card_with_an_agent_outside(&s, &fake).await;
    s.service.end_full_access_sweep().await;
    assert!(!s.chat(chat).sandboxed(), "its time isn't over yet");
    assert!(!outside.shut_down.load(Ordering::SeqCst));

    s.clock.advance_ms(61 * 60_000);
    assert!(
        swept(&s, &outside).await,
        "the sweep ends the agent outside"
    );
    let record = s.chat(chat);
    assert!(record.sandboxed());
    assert_eq!(record.full_access_until_ms, None);
    assert_eq!(record.status, ChatStatus::NeedsYou, "the card stays");

    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Shorten))
        .await
        .unwrap();
    let codex = next_agent(&s, &fake, 3).await;
    assert_eq!(wait_sent(&codex, 1).await, ["go on"]);
    assert!(s.chat(chat).sandboxed());
}

/// A sandboxed chat whose old agent is still alive while a message waits
/// for the handover card.
async fn card_with_the_old_agent_alive(s: &Setup, fake: &FakeLauncher) -> (ChatId, Arc<FakeAgent>) {
    let chat = long_chat(s, fake).await;
    let claude = fake.latest();
    s.service.send(chat, "before").await.unwrap();
    wait_sent(&claude, 8).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    claude.end_turn();
    idle(s, chat, ChatStatus::NeedsYou).await;
    assert!(!claude.shut_down.load(Ordering::SeqCst), "still alive");
    (chat, claude)
}

/// #425: a turn the old agent starts itself at the card isn't part of the
/// user's last turn. When it fails, there is nothing to retry: the
/// message before the card was answered long ago and isn't sent again.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_own_turn_at_the_card_doesnt_offer_the_previous_message() {
    use aitvaras_agents::{FailureKind, TurnOrigin, WakeReason};
    use aitvaras_store::turns;
    let (s, fake) = with_models().await;
    let (chat, claude) = card_with_the_old_agent_alive(&s, &fake).await;
    let last = |s: &Setup| s.store.read(|c| turns::last_input(c, chat)).unwrap();
    assert_eq!(last(&s).as_deref(), Some("before"));

    claude.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
    });
    idle(&s, chat, ChatStatus::Running).await;
    assert_eq!(last(&s), None, "its own turn has no message");
    claude.emit(turn_ended(TurnOutcome::Failed(FailureKind::Crashed)));
    idle(&s, chat, ChatStatus::Failed).await;

    assert_eq!(last(&s), None, "nothing to retry");
    let queue: Vec<String> = s.queue(chat).into_iter().map(|q| q.text).collect();
    assert_eq!(queue, ["go on"], "the held message waits, once");
    assert_eq!(wait_sent(&claude, 8).await.len(), 8, "nothing was resent");
}

/// #425: while a turn the old agent started itself is open at the card,
/// the card's answer would end that agent mid-turn. It is refused with the
/// reason, in every form; the turn and its request go on, the message
/// stays held, and the card is answered once the turn has ended.
#[tokio::test(flavor = "multi_thread")]
async fn the_card_isnt_answered_while_an_own_turn_is_open() {
    use aitvaras_agents::{TurnOrigin, WakeReason};
    let (s, fake) = with_models().await;
    let (chat, claude) = card_with_the_old_agent_alive(&s, &fake).await;
    claude.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
    });
    let request = asks(&s, chat, &claude).await;

    for answer in [
        HandoverAnswer::Send(Choice::Shorten),
        HandoverAnswer::Send(Choice::Summarize),
        HandoverAnswer::Cancel,
    ] {
        let refused = s.service.answer_handover(chat, answer).await;
        let Err(ChatError::Invalid(reason)) = refused else {
            panic!("{refused:?}");
        };
        assert!(reason.contains("still working"), "{reason}");
    }
    assert!(!shut_down_soon(&claude).await, "its turn goes on");
    assert_eq!(s.queue(chat).len(), 1, "the message stays held");
    assert_eq!(fake.launched(), 1, "nothing started");
    s.service
        .answer_plan(chat, &request, true, None)
        .await
        .unwrap();

    idle(&s, chat, ChatStatus::Running).await;

    // The turn ends, the card is back, and its answer sends the message.
    claude.end_turn();
    idle(&s, chat, ChatStatus::NeedsYou).await;
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Shorten))
        .await
        .unwrap();
    let codex = next_agent(&s, &fake, 2).await;
    assert_eq!(wait_sent(&codex, 1).await, ["go on"]);
    assert!(s.queue(chat).is_empty());
}

/// Review of #425: a second answer to the card (a double click, another
/// device) that arrives while the first one's switch is under way waits
/// for it and then sees what it did. It is never applied over the new
/// agent's turn: nothing is sent into that turn, the chat stays Running,
/// and the card doesn't come back.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_answer_during_the_switch_changes_nothing() {
    let (s, fake) = with_models().await;
    let (chat, claude) = card_with_the_old_agent_alive(&s, &fake).await;
    s.service.send(chat, "second").await.unwrap();
    // Ending the old agent takes a while: the switch holds the chat then.
    claude.shutdown_ms.store(300, Ordering::SeqCst);

    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Shorten))
        .await
        .unwrap();
    for _ in 0..500 {
        if claude.shut_down.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    assert!(claude.shut_down.load(Ordering::SeqCst), "the switch began");
    for answer in [
        HandoverAnswer::Send(Choice::Shorten),
        HandoverAnswer::Send(Choice::Summarize),
        HandoverAnswer::Cancel,
    ] {
        let late = s.service.answer_handover(chat, answer).await;
        assert!(late.is_err(), "{late:?}");
    }

    let codex = next_agent(&s, &fake, 2).await;
    assert_eq!(wait_sent(&codex, 1).await, ["go on"]);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(codex.sent(), ["go on"], "nothing went into its turn");
    assert_eq!(s.chat(chat).status, ChatStatus::Running);
    let card = s.store.read(|conn| backends::wait(conn, chat)).unwrap();
    assert_eq!(card, None, "the card is gone");
    let queue: Vec<String> = s.queue(chat).into_iter().map(|q| q.text).collect();
    assert_eq!(queue, ["second"], "the next message waits its turn");
}

/// Review of #425: Send and Cancel answered at the same moment (two
/// devices). Whichever wins, no card is left for a message that is gone:
/// either the message went to the new agent, or it came back for the
/// editor and nothing waits.
#[tokio::test(flavor = "multi_thread")]
async fn send_and_cancel_at_once_leave_no_card_without_a_message() {
    for _ in 0..6 {
        let (s, fake) = with_models().await;
        let (chat, _claude) = card_with_the_old_agent_alive(&s, &fake).await;
        let (sent, cancelled) = tokio::join!(
            s.service
                .answer_handover(chat, HandoverAnswer::Send(Choice::Shorten)),
            s.service.answer_handover(chat, HandoverAnswer::Cancel),
        );
        let returned = matches!(cancelled, Ok(Some(_)));
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let card = s.store.read(|conn| backends::wait(conn, chat)).unwrap();
        let queue = s.queue(chat);
        if returned {
            assert!(queue.is_empty(), "given back, not queued too");
            assert_eq!(card, None, "{sent:?} {cancelled:?}");
            assert_eq!(fake.launched(), 1, "and not sent");
            assert_ne!(s.chat(chat).status, ChatStatus::NeedsYou);
        } else {
            let codex = next_agent(&s, &fake, 2).await;
            assert_eq!(wait_sent(&codex, 1).await, ["go on"]);
            assert!(queue.is_empty());
        }
    }
}

/// #441: the old agent's own turn is open at the card and waits for the
/// user. Picking that agent again takes the switch and the card back, but
/// the turn and its question stay: the held message goes when the turn has
/// ended, once, and never into the open turn.
#[tokio::test(flavor = "multi_thread")]
async fn picking_the_old_agent_during_its_own_turn_at_the_card_waits_for_its_end() {
    use aitvaras_agents::{TurnOrigin, WakeReason};
    let (s, fake) = with_models().await;
    let (chat, claude) = card_with_the_old_agent_alive(&s, &fake).await;
    claude.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
    });
    let request = asks(&s, chat, &claude).await;
    let sent = claude.sent().len();

    s.service.set_agent(chat, CLAUDE, "", "").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(claude.sent().len(), sent, "nothing went into the open turn");
    assert_eq!(
        s.chat(chat).status,
        ChatStatus::NeedsYou,
        "the turn's question still waits"
    );
    let card = s.store.read(|conn| backends::wait(conn, chat)).unwrap();
    assert_eq!(card, None, "no switch, so no card");
    assert_eq!(s.queue(chat).len(), 1, "the message waits for the turn");

    s.service
        .answer_plan(chat, &request, true, None)
        .await
        .unwrap();
    idle(&s, chat, ChatStatus::Running).await;
    claude.end_turn();
    assert_eq!(wait_sent(&claude, sent + 1).await[sent], "go on");
    assert!(s.queue(chat).is_empty());
    assert_eq!(fake.launched(), 1, "nothing went to Codex");
}

/// #443: a card on a stopped chat (the app quit while the summary was
/// written). "Continue with" the agent the chat still runs on takes the
/// switch back, so the card goes too, as when that agent is picked: the
/// held message is sent as it is, once, after the continued turn.
#[tokio::test(flavor = "multi_thread")]
async fn continue_with_the_running_agent_releases_the_card() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await
        .unwrap();
    let claude = next_agent(&s, &fake, 2).await;
    wait_sent(&claude, 1).await;

    let again = Arc::new(FakeLauncher::default());
    let s = s.restart(again.clone()).await;
    assert_eq!(s.chat(chat).status, ChatStatus::Stopped);
    assert!(s.store.read(|c| backends::wait(c, chat)).unwrap().is_some());
    let seq = s.chat(chat).rows;
    // As after Stop: nothing goes by itself until the user acts.
    s.store
        .write(move |ctx| {
            aitvaras_store::turns::pause_automation(ctx, chat, true)?;
            aitvaras_store::turns::set_queue_paused(ctx, chat, true)
        })
        .await
        .unwrap();

    s.service.continue_with(chat, seq, CLAUDE).await.unwrap();
    let claude = next_agent(&s, &again, 1).await;
    assert_eq!(wait_sent(&claude, 1).await, [aitvaras_chat::CONTINUE_TEXT]);
    let card = s.store.read(|conn| backends::wait(conn, chat)).unwrap();
    assert_eq!(card, None, "no switch, so no card");
    assert!(!s.chat(chat).switch_pending());
    claude.end_turn();
    assert_eq!(wait_sent(&claude, 2).await[1], "go on");
    claude.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    assert!(s.queue(chat).is_empty());
    assert_eq!(claude.sent().len(), 2, "once");
    assert_eq!(again.launched(), 1, "nothing went to Codex");
}

/// #441: the held message is deleted while its switch is under way (the
/// old agent takes a while to end). Without the message no turn starts, so
/// the chat doesn't go to the new agent with nothing sent: the switch
/// waits for the next message, and the card goes with its message.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_deleted_during_its_switch_leaves_the_switch_waiting() {
    let (s, fake) = with_models().await;
    let (chat, claude) = card_with_the_old_agent_alive(&s, &fake).await;
    let held = s.queue(chat)[0].id;
    claude.shutdown_ms.store(300, Ordering::SeqCst);
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Shorten))
        .await
        .unwrap();
    for _ in 0..500 {
        if claude.shut_down.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    assert!(claude.shut_down.load(Ordering::SeqCst), "the switch began");
    s.service.delete_queued(chat, held).await.unwrap();

    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    let record = s.chat(chat);
    assert!(record.switch_pending(), "not switched with nothing sent");
    assert_eq!(record.ran, "claude");
    assert_eq!(fake.launched(), 1, "nothing went to Codex");
    assert!(!record.status.is_active(), "{:?}", record.status);
    let card = s.store.read(|conn| backends::wait(conn, chat)).unwrap();
    assert_eq!(card, None, "no card without its message");

    // The next message is asked about with its own card.
    s.service.send(chat, "instead").await.unwrap();
    idle(&s, chat, ChatStatus::NeedsYou).await;
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Shorten))
        .await
        .unwrap();
    let codex = next_agent(&s, &fake, 2).await;
    assert_eq!(wait_sent(&codex, 1).await, ["instead"]);
    assert!(codex.catch_ups()[0].is_some());
}

/// #441: the old agent is picked again while it writes the summary for
/// the new one. The summary's turn goes on, nothing goes into it, and the
/// message that waited for the summary is sent when that turn has ended,
/// without waiting in a paused queue.
#[tokio::test(flavor = "multi_thread")]
async fn picking_the_old_agent_during_the_summary_sends_the_message_after_it() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await
        .unwrap();
    let claude = next_agent(&s, &fake, 2).await;
    wait_sent(&claude, 1).await;

    s.service.set_agent(chat, CLAUDE, "", "").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(claude.sent().len(), 1, "nothing went into the summary");
    assert_eq!(s.chat(chat).status, ChatStatus::Running);

    answer(&claude, "sum", "The summary.");
    claude.end_turn();
    assert_eq!(wait_sent(&claude, 2).await[1], "go on");
    assert!(s.queue(chat).is_empty());
    assert_eq!(fake.launched(), 2, "nothing went to Codex");
}

/// Review of #441: the summary came back empty, so the card is back and
/// the queue still paused for it. The old agent starts a turn of its own
/// and the user picks that agent again: when the turn has ended the held
/// message goes, and doesn't wait in a queue paused for a summary nobody
/// waits for.
#[tokio::test(flavor = "multi_thread")]
async fn picking_the_old_agent_after_a_failed_summary_lets_the_queue_go_on() {
    use aitvaras_agents::{TurnOrigin, WakeReason};
    for own_turn in [true, false] {
        let (s, fake) = with_models().await;
        let (chat, claude) = card_with_the_old_agent_alive(&s, &fake).await;
        let sent = claude.sent().len();
        s.service
            .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
            .await
            .unwrap();
        wait_sent(&claude, sent + 1).await;
        claude.end_turn();
        idle(&s, chat, ChatStatus::NeedsYou).await;

        if own_turn {
            claude.emit(AgentEvent::TurnStarted {
                origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
            });
            idle(&s, chat, ChatStatus::Running).await;
        }
        s.service.set_agent(chat, CLAUDE, "", "").await.unwrap();
        if own_turn {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            assert_eq!(claude.sent().len(), sent + 1, "not into its turn");
            claude.end_turn();
        }
        assert_eq!(wait_sent(&claude, sent + 2).await[sent + 1], "go on");
        assert!(s.queue(chat).is_empty(), "own turn: {own_turn}");
    }
}

/// Review of #441: the card's answers and picking an agent go one after
/// the other. An answer that is already switching the chat finishes: the
/// message goes to the new agent with that answer. Picking the old agent
/// meanwhile is a switch back, from the next message.
#[tokio::test(flavor = "multi_thread")]
async fn picking_the_old_agent_during_the_switch_switches_back_afterwards() {
    let (s, fake) = with_models().await;
    let (chat, claude) = card_with_the_old_agent_alive(&s, &fake).await;
    claude.shutdown_ms.store(300, Ordering::SeqCst);
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Shorten))
        .await
        .unwrap();
    for _ in 0..500 {
        if claude.shut_down.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    assert!(claude.shut_down.load(Ordering::SeqCst), "the switch began");
    s.service.set_agent(chat, CLAUDE, "", "").await.unwrap();

    let codex = next_agent(&s, &fake, 2).await;
    assert_eq!(wait_sent(&codex, 1).await, ["go on"]);
    let record = s.chat(chat);
    assert_eq!(
        (record.ran.as_str(), record.agent.as_str()),
        ("codex", "claude")
    );
    let card = s.store.read(|conn| backends::wait(conn, chat)).unwrap();
    assert_eq!(card, None);
    codex.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.service.send(chat, "back").await.unwrap();
    let claude = next_agent(&s, &fake, 3).await;
    assert_eq!(wait_sent(&claude, 1).await, ["back"]);
}

/// Review of #441: an own turn of the old agent failed at the card, which
/// pauses the queue, and it starts another one. Picking that agent again
/// is the user's word that the held message goes: after the turn, it does.
#[tokio::test(flavor = "multi_thread")]
async fn picking_the_old_agent_after_a_failed_own_turn_sends_the_message() {
    use aitvaras_agents::{FailureKind, TurnOrigin, WakeReason};
    let (s, fake) = with_models().await;
    let (chat, claude) = card_with_the_old_agent_alive(&s, &fake).await;
    let sent = claude.sent().len();
    let own_turn = || {
        claude.emit(AgentEvent::TurnStarted {
            origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
        });
    };
    own_turn();
    idle(&s, chat, ChatStatus::Running).await;
    claude.emit(turn_ended(TurnOutcome::Failed(FailureKind::Crashed)));
    idle(&s, chat, ChatStatus::Failed).await;
    own_turn();
    idle(&s, chat, ChatStatus::Running).await;

    s.service.set_agent(chat, CLAUDE, "", "").await.unwrap();
    claude.end_turn();
    assert_eq!(wait_sent(&claude, sent + 1).await[sent], "go on");
    assert!(s.queue(chat).is_empty());
}

/// Review of #441: a card whose message was deleted has nothing to send.
/// Going back to the running agent takes that card away, but the user's
/// Stop stays: nothing held justifies starting automation again.
#[tokio::test(flavor = "multi_thread")]
async fn a_card_without_its_message_doesnt_lift_a_stop() {
    for continue_with in [true, false] {
        let (s, fake) = with_models().await;
        let chat = long_chat(&s, &fake).await;
        let claude = fake.latest();
        s.service.send(chat, "more").await.unwrap();
        wait_sent(&claude, 8).await;
        claude.emit(turn_ended(TurnOutcome::UsageLimit {
            resets_at: None,
            limit: None,
        }));
        idle(&s, chat, ChatStatus::Stopped).await;
        s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
        s.service.send(chat, "go on").await.unwrap();
        idle(&s, chat, ChatStatus::NeedsYou).await;
        let held = s.queue(chat)[0].id;
        s.service.delete_queued(chat, held).await.unwrap();
        s.service.stop(chat).await.unwrap();
        assert!(s.chat(chat).automation_paused);

        if continue_with {
            let seq = s.chat(chat).rows;
            s.service.continue_with(chat, seq, CLAUDE).await.unwrap();
        } else {
            s.service.set_agent(chat, CLAUDE, "", "").await.unwrap();
        }
        assert!(
            s.chat(chat).automation_paused,
            "continue_with: {continue_with}"
        );
    }
}

/// Review of #441: the held message is deleted while its summary is
/// written, and the old agent is picked again. The queue was paused for
/// the summary, not by the user, so a message behind the deleted one goes
/// when the summary's turn has ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_behind_a_deleted_one_goes_after_the_summary() {
    let (s, fake) = with_models().await;
    let (chat, claude) = card_with_the_old_agent_alive(&s, &fake).await;
    let sent = claude.sent().len();
    let held = s.queue(chat)[0].id;
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await
        .unwrap();
    wait_sent(&claude, sent + 1).await;
    s.service.send(chat, "second").await.unwrap();
    s.service.delete_queued(chat, held).await.unwrap();

    s.service.set_agent(chat, CLAUDE, "", "").await.unwrap();
    answer(&claude, "sum", "The summary.");
    claude.end_turn();
    assert_eq!(wait_sent(&claude, sent + 2).await[sent + 1], "second");
    assert!(s.queue(chat).is_empty());
}

/// The old agent's naming run ends with its session: nothing could stop it
/// later, when the chat is deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_switch_ends_the_old_agents_naming_run() {
    let (s, fake) = with_models().await;
    fake.hold_reviews();
    let (chat, _claude) = chat_with_history(&s, &fake, "Ok lets start").await;
    let wait = std::time::Duration::from_secs(20);
    let tick = std::time::Duration::from_millis(2);
    tokio::time::timeout(wait, async {
        while fake.name_prompts.lock().unwrap().is_empty() {
            tokio::time::sleep(tick).await;
        }
    })
    .await
    .expect("the question");
    let run = fake.runs.lock().unwrap()[0].clone();
    assert!(!run.shut_down.load(Ordering::SeqCst));

    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "next step").await.unwrap();
    next_agent(&s, &fake, 2).await;
    tokio::time::timeout(wait, async {
        while !run.shut_down.load(Ordering::SeqCst) {
            tokio::time::sleep(tick).await;
        }
    })
    .await
    .expect("the end of the run");
}

/// Stop and continue on a silent summary asks for the summary again; the
/// user's message still waits for it, alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_summary_is_asked_for_again() {
    let (s, fake) = with_models().await;
    let chat = long_chat(&s, &fake).await;
    s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    s.service
        .set_quiet_after(std::time::Duration::from_millis(200));
    s.service
        .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
        .await
        .unwrap();
    s.wait_until("silence", |s| s.service.live(chat).stuck.map(|_| ()))
        .await;
    let before = fake.launched();
    s.service.stop_and_continue(chat).await.unwrap();
    s.wait_until("the second request", |_| {
        (fake.launched() == before + 1 && !fake.latest().sent().is_empty()).then_some(())
    })
    .await;
    assert!(
        fake.latest().sent()[0].contains("structured handover"),
        "{:?}",
        fake.latest().sent()
    );
    let queue: Vec<String> = s.queue(chat).into_iter().map(|item| item.text).collect();
    assert_eq!(queue, ["go on"]);
}

/// After an outage it is asked for by itself, and no row says that the user
/// stopped it. A real Stop still wins.
#[tokio::test(flavor = "multi_thread")]
async fn a_summary_goes_on_after_an_outage_unless_the_user_stops_it() {
    for stops in [false, true] {
        let (s, fake) = with_models().await;
        let chat = long_chat(&s, &fake).await;
        s.service.set_agent(chat, CODEX, "m-1", "").await.unwrap();
        s.service.send(chat, "go on").await.unwrap();
        s.service
            .answer_handover(chat, HandoverAnswer::Send(Choice::Summarize))
            .await
            .unwrap();
        let asked = || {
            let sent = fake.latest().sent();
            sent.last()
                .is_some_and(|text| text.contains("structured handover"))
        };
        poll("the first request", asked).await;
        let network = watched(&s);
        let before = fake.launched();
        let agent = fake.latest();
        agent.hangs_interrupt.store(stops, Ordering::SeqCst);
        tokio::time::sleep(WINDOW / 4).await;
        network.outage().await;
        if stops {
            poll("the interrupt", || agent.interrupted.load(Ordering::SeqCst)).await;
            s.service.stop(chat).await.unwrap();
            tokio::time::sleep(WINDOW * 3).await;
            assert_eq!(fake.launched(), before);
            assert!(s.chat(chat).automation_paused);
            continue;
        }
        poll("the second request", || {
            fake.launched() == before + 1 && asked()
        })
        .await;
        s.wait_until("the note", |s| {
            let rows = s.rows(chat);
            rows.contains(&Row::Marker(Marker::Reconnected))
                .then_some(())
        })
        .await;
        let stopped = Row::Marker(Marker::Stopped(TurnOutcome::Interrupted));
        assert!(!s.rows(chat).contains(&stopped), "{:?}", s.rows(chat));
    }
}

/// Full access was chosen for the agent that runs. With a local model picked
/// for the next message, the chat says that one runs inside, and once the
/// turn is over Full access is too (#597).
#[tokio::test(flavor = "multi_thread")]
async fn full_access_ends_with_the_turn_when_a_local_model_waits() {
    let (s, fake) = with_models().await;
    let (chat, first) = chat_on(&s, &fake, CLAUDE, "one").await;
    first.end_turn();
    idle(&s, chat, ChatStatus::Idle).await;
    s.service.set_mode(chat, Mode::FullAccess).await.unwrap();
    s.service.send(chat, "two").await.unwrap();
    let outside = next_agent(&s, &fake, 2).await;
    wait_sent(&outside, 1).await;
    s.service.set_agent(chat, PI, "m-1", "").await.unwrap();
    let record = s.chat(chat);
    assert_eq!(record.mode, Mode::FullAccess, "the turn keeps its mode");
    assert_eq!(s.service.sandbox(&record), (false, Some(true)));

    outside.end_turn();
    assert!(shut_down(&outside).await);
    s.wait_until("the mode before", |s| {
        (s.chat(chat).mode != Mode::FullAccess).then_some(())
    })
    .await;
    assert_eq!(s.service.sandbox(&s.chat(chat)), (true, None));
}

//! Full access that starts and ends during a turn (D14): which open cards
//! it answers, what still asks, and what a turn that outlives it may do.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use aitvaras_agents::{AgentEvent, AgentKind, Answer, RequestId, RequestKind};
use aitvaras_model::{ApprovalCard, ApprovalScope, ChatId, DecidedBy, Mode, Outcome, ProjectId};
use aitvaras_store::approvals;
use aitvaras_store::chats::{self, ChatStatus};
use common::{FakeAgent, FakeLauncher, Says, Setup, WINDOW, poll, setup, watched};
use serde_json::{Value, json};

const MINUTE: u64 = 60_000;

struct World {
    s: Setup,
    fake: Arc<FakeLauncher>,
    chat: ChatId,
    agent: Arc<FakeAgent>,
}

/// A chat whose first turn runs in `mode`, inside the sandbox.
async fn running(kind: AgentKind, mode: Mode, says: Says) -> World {
    let fake = Arc::new(FakeLauncher::default());
    fake.says(says);
    let s = setup(fake.clone()).await;
    let chat = s
        .service
        .start_chat_in_mode(ProjectId::GENERAL, kind, "Go on.", Some(mode))
        .await
        .unwrap();
    s.wait_until("the agent", |_| (fake.launched() == 1).then_some(()))
        .await;
    let agent = fake.latest();
    World {
        s,
        fake,
        chat,
        agent,
    }
}

/// A Claude chat whose turn began in Full access, so it runs outside the
/// sandbox; before that it was in `before`.
async fn outside(before: Mode, says: Says) -> World {
    let mut w = running(AgentKind::Claude, before, says).await;
    w.agent.end_turn();
    w.s.finish_turn(w.chat, None).await;
    w.s.service
        .set_mode(w.chat, Mode::FullAccess)
        .await
        .unwrap();
    w.s.service.send(w.chat, "outside").await.unwrap();
    w.s.wait_until("the relaunch", |_| (w.fake.launched() == 2).then_some(()))
        .await;
    w.agent = w.fake.latest();
    assert!(!w.fake.modes.lock().unwrap()[1].sandboxed());
    w
}

impl World {
    fn ask(&self, id: &str, tool: &str, input: Value) {
        self.agent.emit(AgentEvent::Request {
            id: RequestId(id.into()),
            call: Some(format!("call-{id}")),
            kind: RequestKind::Approval {
                tool: tool.into(),
                input,
            },
        });
    }

    fn cards(&self) -> Vec<ApprovalCard> {
        self.s.store.read(approvals::pending).unwrap()
    }

    async fn wait_cards(&self, n: usize) {
        self.s
            .wait_until("the cards", |_| (self.cards().len() == n).then_some(()))
            .await;
    }

    /// Whether the agent's request `id` was allowed; `None`: not answered.
    fn allowed(&self, id: &str) -> Option<bool> {
        let answers = self.agent.answers();
        let (_, answer) = answers.iter().find(|(request, _)| request == id)?;
        Some(matches!(answer, Answer::Allow { .. }))
    }

    async fn runs(&self, id: &str) {
        poll(id, || self.allowed(id).is_some()).await;
        assert_eq!(self.allowed(id), Some(true), "{id}");
    }

    async fn full(&self, open: bool) {
        self.s
            .service
            .set_full_access(self.chat, open)
            .await
            .unwrap();
    }

    /// The call asks; denied, so the next one can.
    async fn is_asked(&self, id: &str, tool: &str, input: Value) -> ApprovalCard {
        self.ask(id, tool, input);
        let card = self.s.pending_card().await;
        assert_eq!(self.allowed(id), None, "{id} ran");
        self.s.engine.deny(card.id, None).await.unwrap();
        poll(id, || self.allowed(id).is_some()).await;
        card
    }
}

fn shell(command: &str) -> Value {
    json!({ "command": command })
}

struct Here;

#[async_trait::async_trait]
impl aitvaras_chat::TurnContext for Here {
    fn device(&self) -> Option<String> {
        None
    }

    fn facts(&self, _: &std::path::Path) -> Option<String> {
        Some("You run on Mac.".into())
    }
}

/// Every turn says which mode it runs in: a resumed agent remembers what
/// held in another one, such as a tool for leaving the sandbox.
#[tokio::test(flavor = "multi_thread")]
async fn every_turn_says_its_mode_and_whether_it_has_a_sandbox() {
    let mut w = running(AgentKind::Claude, Mode::Auto, Says::NoReviewer).await;
    w.s.service.set_context(Arc::new(Here));
    let facts = |agent: &FakeAgent| agent.catch_ups().last().cloned().flatten();
    for (at, (mode, says)) in [
        (Mode::Auto, "now: Auto, inside Aitvaras's sandbox."),
        (
            Mode::FullAccess,
            "now: Full access, outside Aitvaras's sandbox.",
        ),
        (Mode::Ask, "now: Ask, inside Aitvaras's sandbox."),
    ]
    .into_iter()
    .enumerate()
    {
        w.agent.end_turn();
        w.s.finish_turn(w.chat, None).await;
        w.s.service.set_mode(w.chat, mode).await.unwrap();
        w.s.service.send(w.chat, "next").await.unwrap();
        // A new process for each mode but the first, which goes on.
        w.s.wait_until("the process", |_| {
            (w.fake.launched() > at
                && facts(&w.fake.latest()).is_some_and(|said| said.contains(says)))
            .then_some(())
        })
        .await;
        w.agent = w.fake.latest();
        let said = facts(&w.agent).unwrap();
        assert!(said.starts_with("You run on Mac. "), "{said}");
        assert!(said.contains(says), "{said}");
        assert_eq!(
            said.contains("run_outside_sandbox"),
            mode == Mode::FullAccess
        );
    }
}

/// The maintainer's case: a chat that keeps asking. The open cards that
/// Full access wouldn't have shown are answered, every later call runs, and
/// the chat stops waiting. The log names Full access.
#[tokio::test(flavor = "multi_thread")]
async fn picking_full_access_answers_the_ordinary_cards_and_the_turn_goes_on() {
    let w = running(AgentKind::Claude, Mode::Ask, Says::NoReviewer).await;
    w.ask("a", "Bash", shell("make test"));
    w.ask("b", "Write", json!({ "file_path": "/etc/example" }));
    w.wait_cards(2).await;
    w.full(true).await;
    w.runs("a").await;
    w.runs("b").await;
    w.ask("c", "Bash", shell("make lint"));
    w.runs("c").await;
    assert!(w.cards().is_empty());
    w.s.wait_until("the turn to go on", |s| {
        (s.chat(w.chat).status == ChatStatus::Running).then_some(())
    })
    .await;
    let entries = w.s.wait_until("three entries", |s| {
        Some(s.entries()).filter(|entries| entries.len() == 3)
    });
    for entry in entries.await {
        assert_eq!(
            entry.outcome,
            Outcome::Succeeded {
                decided_by: DecidedBy::FullAccess
            }
        );
    }
    // The process can't leave the sandbox during the turn.
    assert_eq!(w.fake.launched(), 1);
    assert_eq!(w.s.service.sandbox(&w.s.chat(w.chat)), (true, Some(false)));
}

/// What asks in every mode keeps its card, and so do open cards of the
/// fixed list and of commands nobody could read: picking a mode is no
/// answer to a force push.
#[tokio::test(flavor = "multi_thread")]
async fn critical_cards_stay_open() {
    for mode in [Mode::Ask, Mode::Auto] {
        let w = running(AgentKind::Claude, mode, Says::Allow).await;
        let critical = [
            ("push", "Bash", shell("git push --force origin main")),
            ("argv", "Bash", json!({ "command": ["git", 7] })),
            (
                "leave",
                "mcp__aitvaras__run_outside_sandbox",
                shell("make test"),
            ),
        ];
        let count = critical.len();
        for (id, tool, input) in critical {
            w.ask(id, tool, input);
        }
        w.wait_cards(count).await;
        w.full(false).await;
        // An ordinary call after them runs, so the choice has arrived.
        w.ask("ordinary", "Bash", shell("make test"));
        w.runs("ordinary").await;
        assert_eq!(w.cards().len(), count);
        assert_eq!(w.agent.answers().len(), 1);
        assert_eq!(w.s.chat(w.chat).status, ChatStatus::NeedsYou);
        // Leaving the sandbox asks in Full access as well.
        w.ask("again", "mcp__aitvaras__run_outside_sandbox", shell("ls"));
        w.wait_cards(count + 1).await;
        assert_eq!(w.allowed("again"), None);
    }
}

/// On Pi every command asks, so Full access has to answer those cards, but
/// not the fixed list's. Its process keeps the sandbox.
#[tokio::test(flavor = "multi_thread")]
async fn on_pi_ordinary_commands_go_on_and_critical_ones_wait() {
    let w = running(AgentKind::Pi, Mode::Auto, Says::NoReviewer).await;
    w.ask("test", "bash", shell("npm test"));
    w.ask("push", "bash", shell("git push --force"));
    w.wait_cards(2).await;
    w.full(true).await;
    w.runs("test").await;
    assert_eq!(w.cards().len(), 1);
    assert_eq!(w.allowed("push"), None);
    assert_eq!(w.s.service.sandbox(&w.s.chat(w.chat)), (true, None));
    // Off again: the next command asks, and reads still run.
    w.s.service.end_full_access(w.chat).await.unwrap();
    assert_eq!(w.s.chat(w.chat).mode, Mode::Auto);
    w.ask("read", "bash", shell("git status"));
    w.runs("read").await;
    w.ask("more", "bash", shell("npm test"));
    w.wait_cards(2).await;
    assert_eq!(w.allowed("more"), None);
}

/// A call the reviewer still judges, and one it blocked.
#[tokio::test(flavor = "multi_thread")]
async fn calls_at_the_reviewer_go_on() {
    let w = running(AgentKind::Claude, Mode::Auto, Says::Allow).await;
    w.fake.hold_reviews();
    w.ask("judged", "Bash", shell("make test"));
    poll("the review", || !w.fake.prompts().is_empty()).await;
    w.full(false).await;
    w.runs("judged").await;
    assert!(w.cards().is_empty());

    let w = running(AgentKind::Claude, Mode::Auto, Says::Block).await;
    w.ask("blocked", "Bash", shell("make test"));
    w.wait_cards(1).await;
    w.full(false).await;
    w.runs("blocked").await;
}

/// Another chat's cards wait on.
#[tokio::test(flavor = "multi_thread")]
async fn it_is_for_one_chat() {
    let w = running(AgentKind::Claude, Mode::Ask, Says::NoReviewer).await;
    let other =
        w.s.service
            .start_chat_in_mode(
                ProjectId::GENERAL,
                AgentKind::Claude,
                "other",
                Some(Mode::Ask),
            )
            .await
            .unwrap();
    w.s.wait_until("the second agent", |_| {
        (w.fake.launched() == 2).then_some(())
    })
    .await;
    let there = w.fake.latest();
    there.request("there", "Bash");
    w.ask("here", "Bash", shell("make test"));
    w.wait_cards(2).await;
    w.full(true).await;
    w.runs("here").await;
    there.request("later", "Bash");
    w.wait_cards(2).await;
    assert!(there.answers().is_empty());
    assert_eq!(w.s.chat(other).mode, Mode::Ask);
}

/// Turned off during a turn outside the sandbox: Ask and Auto count on the
/// sandbox, so until the turn ends every call asks, a read and a call the
/// project allows too, and no reviewer decides. Then the process ends.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_left_outside_asks_about_everything() {
    let w = outside(Mode::Auto, Says::NoReviewer).await;
    // The user once allowed the whole shell in this project.
    w.s.service.set_mode(w.chat, Mode::Ask).await.unwrap();
    w.ask("grant", "Bash", shell("make test"));
    let card = w.s.pending_card().await;
    assert!(
        w.s.engine
            .approve(card.id, ApprovalScope::Project)
            .await
            .is_err(),
        "no grant from a turn left outside"
    );
    w.s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    w.runs("grant").await;
    w.full(false).await;
    w.ask("full", "Bash", shell("make test"));
    w.runs("full").await;

    w.fake.says(Says::Allow);
    w.s.service.set_mode(w.chat, Mode::Auto).await.unwrap();
    let before = w.fake.prompts().len();
    w.is_asked("shell", "Bash", shell("make test")).await;
    w.is_asked("read", "Bash", shell("git status")).await;
    w.is_asked("edit", "Edit", json!({ "file_path": "a.txt" }))
        .await;
    w.is_asked("web", "WebSearch", json!({ "query": "x" }))
        .await;
    assert_eq!(w.fake.prompts().len(), before, "a reviewer decided");
    assert!(
        !w.agent.shut_down.load(Ordering::SeqCst),
        "the turn goes on"
    );

    w.agent.end_turn();
    w.s.finish_turn(w.chat, None).await;
    poll("the process to end", || {
        w.agent.shut_down.load(Ordering::SeqCst)
    })
    .await;
    assert_eq!(w.s.service.sandbox(&w.s.chat(w.chat)), (true, None));
}

/// Its time runs out during the turn: the very next call asks, also before
/// anything has noticed the time and stored the new mode.
#[tokio::test(flavor = "multi_thread")]
async fn the_clock_ends_it_for_the_next_call() {
    let w = outside(Mode::Ask, Says::NoReviewer).await;
    w.ask("in", "Bash", shell("make test"));
    w.runs("in").await;
    w.s.service.add_full_access_hour(w.chat).await.unwrap();
    w.s.clock.advance_ms(61 * MINUTE);
    w.ask("added", "Bash", shell("make test"));
    w.runs("added").await;
    w.s.clock.advance_ms(60 * MINUTE);
    assert_eq!(w.s.chat(w.chat).mode, Mode::FullAccess, "not stored yet");
    w.is_asked("late", "Bash", shell("git status")).await;
    w.s.service.end_full_access_sweep().await;
    assert_eq!(w.s.chat(w.chat).mode, Mode::Ask);
    w.is_asked("later", "Bash", shell("make test")).await;
    assert!(!w.agent.shut_down.load(Ordering::SeqCst));
}

/// Full access that began and ended while the process stayed inside: the
/// turn goes on by the mode's usual rules.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_inside_the_sandbox_goes_back_to_its_mode() {
    let w = running(AgentKind::Claude, Mode::Auto, Says::Allow).await;
    w.full(true).await;
    w.ask("full", "Bash", shell("make test"));
    w.runs("full").await;
    assert!(w.fake.prompts().is_empty());
    w.s.service.end_full_access(w.chat).await.unwrap();
    assert_eq!(w.s.chat(w.chat).mode, Mode::Auto);
    w.ask("reviewed", "Bash", shell("make test"));
    w.runs("reviewed").await;
    assert_eq!(w.fake.prompts().len(), 1);
    w.is_asked("push", "Bash", shell("git push --force")).await;
}

/// Without a limit no clock ends it and a restart keeps it. It has no hour
/// to add, the project doesn't start new chats in it, and the usual limit
/// can be chosen again.
#[tokio::test(flavor = "multi_thread")]
async fn without_a_limit_it_holds_until_the_user_ends_it() {
    let w = running(AgentKind::Claude, Mode::Ask, Says::NoReviewer).await;
    w.full(true).await;
    w.agent.end_turn();
    w.s.finish_turn(w.chat, None).await;
    w.s.clock.advance_ms(30 * 24 * 60 * MINUTE);
    w.s.service.end_full_access_sweep().await;
    assert!(w.s.chat(w.chat).full_access_open);

    let fake = Arc::new(FakeLauncher::default());
    let s = w.s.restart(fake.clone()).await;
    let record = s.chat(w.chat);
    assert_eq!(record.mode, Mode::FullAccess);
    assert_eq!(record.full_access_until_ms, None);
    s.service.send(w.chat, "go on").await.unwrap();
    s.wait_until("the agent", |_| (fake.launched() == 1).then_some(()))
        .await;
    assert!(!fake.modes.lock().unwrap()[0].sandboxed());
    fake.latest().request("a", "Bash");
    poll("the answer", || !fake.latest().answers().is_empty()).await;
    assert!(s.store.read(approvals::pending).unwrap().is_empty());
    assert!(s.service.add_full_access_hour(w.chat).await.is_err());

    s.service.set_full_access(w.chat, false).await.unwrap();
    let record = s.chat(w.chat);
    assert!(!record.full_access_open && record.full_access_until_ms.is_some());
    s.service.end_full_access(w.chat).await.unwrap();
    assert_eq!(s.chat(w.chat).mode, Mode::Ask);
    // Off is off: once more changes nothing.
    s.service.end_full_access(w.chat).await.unwrap();
    assert_eq!(s.chat(w.chat).mode, Mode::Ask);
}

/// "Until I turn it off" is for one chat: a new chat started with it, or
/// one that goes from an hour to no limit, leaves the project where it was.
#[tokio::test(flavor = "multi_thread")]
async fn no_limit_never_becomes_the_projects_mode() {
    let starts_in = |s: &Setup| {
        s.store
            .read(|conn| chats::start_mode(conn, ProjectId::GENERAL, "claude"))
            .unwrap()
    };
    let w = running(AgentKind::Claude, Mode::Ask, Says::NoReviewer).await;
    let new =
        w.s.service
            .start_chat_in_mode(
                ProjectId::GENERAL,
                AgentKind::Claude,
                "y",
                Some(Mode::FullAccess),
            )
            .await
            .unwrap();
    assert_eq!(starts_in(&w.s), Mode::FullAccess, "with its usual end");
    w.s.service.set_full_access(new, true).await.unwrap();
    assert_eq!(starts_in(&w.s), Mode::Ask);
    w.s.service.end_full_access(new).await.unwrap();
    assert_eq!(w.s.chat(new).mode, Mode::Ask);

    w.full(false).await;
    assert_eq!(starts_in(&w.s), Mode::FullAccess);
    // A chat that starts because of that hour goes back to Ask as well.
    let inherits =
        w.s.service
            .start_chat(ProjectId::GENERAL, AgentKind::Claude, "z")
            .await
            .unwrap();
    assert_eq!(w.s.chat(inherits).mode, Mode::FullAccess);
    w.s.service.set_full_access(inherits, true).await.unwrap();
    assert_eq!(starts_in(&w.s), Mode::Ask);
    w.s.service.end_full_access(inherits).await.unwrap();
    assert_eq!(w.s.chat(inherits).mode, Mode::Ask);
    w.s.service.end_full_access(w.chat).await.unwrap();
    w.full(false).await;
    w.full(true).await;
    w.s.service.end_full_access(w.chat).await.unwrap();
    assert_eq!(starts_in(&w.s), Mode::Ask);
}

/// Picked right after a send, while the agent still starts: the message was
/// sent in Ask, so its turn runs inside the sandbox, without asking.
#[tokio::test(flavor = "multi_thread")]
async fn picked_while_the_agent_starts_the_turn_stays_inside() {
    for round in 0..20 {
        let fake = Arc::new(FakeLauncher::default());
        let s = setup(fake.clone()).await;
        let chat = s
            .service
            .start_chat_in_mode(
                ProjectId::GENERAL,
                AgentKind::Claude,
                "Go on.",
                Some(Mode::Ask),
            )
            .await
            .unwrap();
        s.service.set_full_access(chat, false).await.unwrap();
        s.wait_until("the agent", |_| (fake.launched() == 1).then_some(()))
            .await;
        assert!(
            fake.modes.lock().unwrap()[0].sandboxed(),
            "round {round}: outside"
        );
        fake.latest().request("a", "Bash");
        poll("the call to run", || !fake.latest().answers().is_empty()).await;
    }
}

/// A turn left outside stays one that asks, also when the user picks Pi for
/// the next message and Full access for that.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_for_the_next_agent_isnt_for_the_turn_left_outside() {
    let w = outside(Mode::Ask, Says::NoReviewer).await;
    w.s.service.end_full_access(w.chat).await.unwrap();
    w.s.service
        .set_agent(w.chat, AgentKind::Pi, "", "")
        .await
        .unwrap();
    w.full(true).await;
    assert_eq!(w.s.service.sandbox(&w.s.chat(w.chat)), (false, Some(true)));
    w.is_asked("left", "Bash", shell("git status")).await;
}

/// The mode chosen while a broken turn is cleaned up (#576) reaches the
/// agent that starts meanwhile: Full access that is off allows nothing.
#[tokio::test(flavor = "multi_thread")]
async fn leaving_full_access_during_the_cleanup_after_a_panic_reaches_the_new_agent() {
    use std::sync::atomic::Ordering;
    let mut w = outside(Mode::Ask, Says::NoReviewer).await;
    w.agent.end_turn();
    w.s.finish_turn(w.chat, None).await;
    w.agent.shutdown_ms.store(300, Ordering::SeqCst);
    *w.agent.panics_in.lock().unwrap() = Some("next_event");
    w.agent.emit(AgentEvent::ContextAdded { bytes: 1 });
    poll("the cleanup", || w.agent.shut_down.load(Ordering::SeqCst)).await;
    let (service, chat) = (w.s.service.clone(), w.chat);
    let sending = tokio::spawn(async move { service.send(chat, "after").await });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    w.s.service.set_mode(w.chat, Mode::Ask).await.unwrap();
    sending.await.unwrap().unwrap();
    poll("the new agent", || w.fake.launched() == 3).await;
    w.agent = w.fake.latest();
    poll("the message", || !w.agent.sent().is_empty()).await;
    w.is_asked("late", "Bash", json!({ "command": "make test" }))
        .await;
}

/// "Stop and continue" on a silent agent that doesn't stop, whose turn then
/// breaks: another session replaces the one the click waits for (#576). While
/// the agent holds the interrupt, the click can't look whether the turn ended,
/// so it misses the instant between the two turns and goes on waiting. Without
/// that it may look right then and end early. The quiet limit is short already.
async fn click_then_break(
    s: &Setup,
    chat: ChatId,
    agent: &FakeAgent,
    waits: bool,
) -> tokio::task::JoinHandle<()> {
    agent.late_interrupt.store(true, Ordering::SeqCst);
    agent.holds_interrupt.store(waits, Ordering::SeqCst);
    s.wait_until("silence", |s| s.service.live(chat).stuck.map(|_| ()))
        .await;
    s.service
        .set_quiet_after(std::time::Duration::from_secs(3600));
    let service = s.service.clone();
    let click = tokio::spawn(async move { service.stop_and_continue(chat).await.unwrap() });
    poll("interrupt", || agent.interrupted.load(Ordering::SeqCst)).await;
    *agent.panics_in.lock().unwrap() = Some("next_event");
    agent.emit(AgentEvent::ContextAdded { bytes: 1 });
    poll("cleanup", || agent.shut_down.load(Ordering::SeqCst)).await;
    click
}

/// The new turn runs: the click that waited so far waits for its time to be
/// up, then ends.
async fn click_ends(agent: &FakeAgent, click: tokio::task::JoinHandle<()>, waits: bool) {
    if waits {
        assert!(!click.is_finished(), "it holds the interrupt");
        agent.holds_interrupt.store(false, Ordering::SeqCst);
    }
    click.await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_and_continue_never_brings_full_access_back_after_a_panic() {
    // The card comes while the click waits, once the click's time was up, or
    // whenever the click ends early.
    for (waits, card_first) in [(true, true), (true, false), (false, true)] {
        let mut w = outside(Mode::Ask, Says::NoReviewer).await;
        w.s.service
            .set_quiet_after(std::time::Duration::from_millis(100));
        poll("the message", || !w.agent.sent().is_empty()).await;
        // A sign, so the new limit counts from here.
        w.agent.emit(AgentEvent::TextDelta {
            item: None,
            text: "x".into(),
        });
        w.agent.shutdown_ms.store(300, Ordering::SeqCst);
        let old = w.agent.clone();
        let click = click_then_break(&w.s, w.chat, &old, waits).await;
        w.s.service.set_mode(w.chat, Mode::Ask).await.unwrap();
        w.s.service.send(w.chat, "after").await.unwrap();
        poll("the new agent", || w.fake.launched() == 3).await;
        w.agent = w.fake.latest();
        poll("the message", || !w.agent.sent().is_empty()).await;
        // Full access, even for a moment, would answer the card with yes.
        if card_first {
            w.ask("late", "Bash", shell("make test"));
            w.wait_cards(1).await;
            click_ends(&old, click, waits).await;
        } else {
            click_ends(&old, click, waits).await;
            assert_eq!(w.s.chat(w.chat).status, ChatStatus::Running);
            assert_eq!(w.fake.launched(), 3, "the new turn goes on");
            w.ask("late", "Bash", shell("make test"));
            w.wait_cards(1).await;
        }
        assert_eq!(w.allowed("late"), None, "Full access came back");
        assert_eq!(w.cards().len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_and_continue_keeps_the_session_of_an_agent_that_came_after_a_panic() {
    for waits in [true, false] {
        let fake = Arc::new(FakeLauncher::default());
        // It never took the message, so the click would forget its session.
        fake.no_ack.store(true, Ordering::SeqCst);
        let s = setup(fake.clone()).await;
        s.service
            .set_quiet_after(std::time::Duration::from_millis(100));
        let chat = s
            .service
            .start_chat(ProjectId::GENERAL, AgentKind::Claude, "work")
            .await
            .unwrap();
        poll("the agent", || fake.launched() == 1).await;
        let first = fake.latest();
        poll("the message", || !first.sent().is_empty()).await;
        first.shutdown_ms.store(300, Ordering::SeqCst);
        let click = click_then_break(&s, chat, &first, waits).await;
        fake.no_ack.store(false, Ordering::SeqCst);
        s.service.send(chat, "after").await.unwrap();
        poll("the new agent", || fake.launched() == 2).await;
        fake.latest().emit(AgentEvent::SessionStarted {
            session: "native-2".into(),
        });
        poll("its session", || s.chat(chat).session.is_some()).await;
        click_ends(&first, click, waits).await;
        assert_eq!(s.chat(chat).session.as_deref(), Some("native-2"));
    }
}

/// After an outage the chat has the limits it has then: Full access that
/// lasts stays, one that ended meanwhile doesn't come back.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_that_goes_on_after_an_outage_keeps_its_limits() {
    for ends in [false, true] {
        let mut w = outside(Mode::Ask, Says::NoReviewer).await;
        let network = watched(&w.s);
        poll("the message", || !w.agent.sent().is_empty()).await;
        tokio::time::sleep(WINDOW / 4).await;
        network.set(0);
        tokio::time::sleep(WINDOW).await;
        if ends {
            w.s.service.set_mode(w.chat, Mode::Ask).await.unwrap();
        }
        network.set(1);
        poll("the new agent", || {
            w.fake.launched() == 3 && !w.fake.latest().sent().is_empty()
        })
        .await;
        assert_eq!(w.fake.modes.lock().unwrap()[2].sandboxed(), ends);
        w.agent = w.fake.latest();
        if ends {
            w.is_asked("a", "Bash", shell("make test")).await;
        } else {
            w.ask("a", "Bash", shell("make test"));
            w.runs("a").await;
        }
    }
}

/// What the user allows in the project reaches the new agent as it is then.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_that_goes_on_after_an_outage_has_its_projects_hosts() {
    let w = running(AgentKind::Codex, Mode::Ask, Says::NoReviewer).await;
    let network = watched(&w.s);
    tokio::time::sleep(WINDOW / 4).await;
    network.outage().await;
    poll("the new agent", || w.fake.launched() == 2).await;
    let hosts = w.fake.hosts.lock().unwrap();
    assert_eq!(hosts[0], hosts[1]);
    let modes = w.fake.modes.lock().unwrap();
    assert_eq!(modes[0], modes[1]);
}

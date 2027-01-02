//! Subchats in the service (#595): the parent's cap on a running turn, and
//! the reports that wait for the parent.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;

use aitvaras_agents::{
    AgentEvent, AgentKind, Answer, FailureKind, RequestId, RequestKind, Role, ToolStatus,
    TurnOutcome,
};
use aitvaras_model::conversation::{Kind, Message, Outcome, Topic};
use aitvaras_model::{ChatId, Mode, ProjectId};
use aitvaras_store::chats::ChatStatus;
use aitvaras_store::subchats::{self, ParentState, Post};
use aitvaras_testkit::agent::turn_ended;
use common::{FakeAgent, FakeLauncher, FakeNetwork, Setup, WINDOW, poll, setup, watched};
use serde_json::json;
use uuid::Uuid;

struct Pair {
    s: Setup,
    fake: Arc<FakeLauncher>,
    parent: ChatId,
    child: ChatId,
    agent: Arc<FakeAgent>,
}

/// A parent in `mode` and a subchat of it in a running turn.
async fn pair(mode: Mode) -> Pair {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let start = async |n: usize, text: &str| {
        let chat = s
            .service
            .start_chat_in_mode(ProjectId::GENERAL, AgentKind::Claude, text, Some(mode))
            .await
            .unwrap();
        s.wait_until("the agent", |_| (fake.launched() == n).then_some(()))
            .await;
        chat
    };
    let parent = start(1, "Go").await;
    let child = start(2, "Look").await;
    s.store
        .write(move |ctx| {
            // Proposed by the parent's agent.
            let id = child.to_string().replace('-', "");
            let sql = format!("UPDATE chats SET user_started = 0 WHERE id = x'{id}'");
            ctx.conn().execute(&sql, ())?;
            subchats::record(ctx, parent, child, None)?;
            subchats::attach(ctx, child, parent, None, None)
        })
        .await
        .unwrap();
    let agent = fake.latest();
    Pair {
        s,
        fake,
        parent,
        child,
        agent,
    }
}

impl Pair {
    fn ask(&self, id: &str) {
        self.agent.emit(AgentEvent::Request {
            id: RequestId(id.into()),
            call: None,
            kind: RequestKind::Approval {
                tool: "Write".into(),
                input: json!({"file_path": "notes.md", "content": "x"}),
            },
        });
    }

    fn question(&self, id: &str) {
        self.agent.emit(AgentEvent::Request {
            id: RequestId(id.into()),
            call: None,
            kind: RequestKind::Questions {
                questions: vec![aitvaras_agents::Question {
                    id: "one".into(),
                    prompt: "Which one?".into(),
                    options: Vec::new(),
                    multiple: false,
                    free_text: true,
                }],
            },
        });
    }

    fn allowed(&self, id: &str) -> Option<bool> {
        let answers = self.agent.answers();
        let (_, answer) = answers.iter().find(|(request, _)| request == id)?;
        Some(matches!(answer, Answer::Allow { .. }))
    }

    fn reports(&self) -> Vec<Message> {
        reports(&self.s)
    }

    fn says(&self, text: &str) {
        self.agent.emit(AgentEvent::Message {
            item: text.into(),
            role: Role::Assistant,
            text: text.into(),
            input: None,
            commentary: false,
        });
    }

    async fn ends(&self, outcome: TurnOutcome) {
        self.agent.emit(turn_ended(outcome));
        self.s
            .wait_until("the end", |s| {
                (!s.chat(self.child).status.is_active()).then_some(())
            })
            .await;
    }
}

fn reports(s: &Setup) -> Vec<Message> {
    let posts = s.store.read(subchats::posts).unwrap();
    posts
        .into_iter()
        .filter_map(|waiting| match waiting.post {
            Post::Message { message } => Some(message),
            _ => None,
        })
        .collect()
}

fn outcome(message: &Message) -> Option<Outcome> {
    match message.draft.topic {
        Some(Topic::Report { outcome }) => Some(outcome),
        _ => None,
    }
}

/// The parent goes back to Ask while its subchat works: the next call asks.
#[tokio::test(flavor = "multi_thread")]
async fn the_parents_mode_counts_in_a_running_turn() {
    let p = pair(Mode::FullAccess).await;
    p.s.service.set_mode(p.parent, Mode::Ask).await.unwrap();
    assert_eq!(p.s.chat(p.child).mode, Mode::Ask);
    p.ask("late");
    p.s.pending_card().await;
    assert_eq!(p.allowed("late"), None);
    // And no choice in the subchat gets above it.
    let _ = p.s.service.set_mode(p.child, Mode::FullAccess).await;
    let _ = p.s.service.set_full_access(p.child, true).await;
    p.s.service.follow_parent(p.child).await;
    assert_eq!(p.s.chat(p.child).mode, Mode::Ask);
    assert_eq!(p.allowed("late"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_has_one_report_that_survives_a_restart() {
    let p = pair(Mode::Ask).await;
    p.says("Three tables.");
    p.ends(TurnOutcome::Completed).await;
    let before = p.reports();
    assert_eq!(before.len(), 1);
    assert_eq!(outcome(&before[0]), Some(Outcome::Finished));
    assert!(before[0].draft.text.contains("Three tables."));
    assert_eq!(before[0].draft.kind, Kind::Request, "it wakes the parent");

    let s = p.s.restart(Arc::new(FakeLauncher::default())).await;
    let after = reports(&s);
    assert_eq!(after, before, "neither lost nor written twice");
}

/// The app quits while a subchat works: its parent hears that it failed.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_cut_off_by_a_restart_is_reported_once() {
    let p = pair(Mode::Ask).await;
    let child = p.child;
    let s = p.s.restart(Arc::new(FakeLauncher::default())).await;
    assert!(!s.chat(child).status.is_active());
    let first = reports(&s);
    assert_eq!(first.len(), 1, "{first:?}");
    let s = s.restart(Arc::new(FakeLauncher::default())).await;
    assert_eq!(reports(&s), first);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_wakes_the_parent_and_a_usage_limit_does_not() {
    let p = pair(Mode::Ask).await;
    p.ends(TurnOutcome::Failed(FailureKind::Provider)).await;
    let failed = p.reports();
    assert_eq!(outcome(&failed[0]), Some(Outcome::Failed));
    assert_eq!(failed[0].draft.kind, Kind::Request);

    let p = pair(Mode::Ask).await;
    p.ends(TurnOutcome::UsageLimit {
        resets_at: None,
        limit: None,
    })
    .await;
    let limited = p.reports();
    assert_eq!(outcome(&limited[0]), Some(Outcome::UsageLimit));
    assert_eq!(limited[0].draft.kind, Kind::Info);
}

/// 8 KB of the answer, cut at a character.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_answer_is_cut_with_a_pointer_to_the_rest() {
    let p = pair(Mode::Ask).await;
    p.says(&"ü".repeat(20_000));
    p.ends(TurnOutcome::Completed).await;
    let text = p.reports().remove(0).draft.text;
    assert!(text.len() < 9 * 1024, "{}", text.len());
    assert!(text.contains("aitvaras_read_project_chat"));
}

/// Stop all ends both; the plain Stop leaves the subchat running.
#[tokio::test(flavor = "multi_thread")]
async fn stop_leaves_subchats_running_and_stop_all_ends_them() {
    let p = pair(Mode::Ask).await;
    p.s.service.stop(p.parent).await.unwrap();
    let stopped = |chat| p.s.chat(chat).status == ChatStatus::Stopped;
    poll("the parent stops", || stopped(p.parent)).await;
    assert!(p.s.chat(p.child).status.is_active());
    p.s.service.stop_all(p.parent).await.unwrap();
    poll("stopped", || {
        p.s.chat(p.child).status == ChatStatus::Stopped
    })
    .await;
    let reports = p.reports();
    assert_eq!(outcome(&reports[0]), Some(Outcome::Stopped));
    assert_eq!(reports[0].draft.kind, Kind::Info, "it wakes nobody");
}

/// An idle parent and its running subchat, both in Full access.
async fn full_pair(open: bool) -> Pair {
    let p = pair(Mode::Ask).await;
    p.s.service.set_full_access(p.parent, open).await.unwrap();
    p.s.service.set_full_access(p.child, open).await.unwrap();
    p.stop_parent().await;
    assert_eq!(p.s.chat(p.child).mode, Mode::FullAccess);
    p
}

impl Pair {
    /// The running turn of the subchat asks about its next call.
    async fn asks_now(&self) {
        assert_eq!(self.s.chat(self.child).mode, Mode::Ask);
        assert!(self.s.chat(self.child).status.is_active());
        self.ask("late");
        self.s.pending_card().await;
        assert_eq!(self.allowed("late"), None);
    }

    async fn stop_parent(&self) {
        self.s.service.stop(self.parent).await.unwrap();
        poll("the parent stops", || {
            self.s.chat(self.parent).status == ChatStatus::Stopped
        })
        .await;
    }

    async fn move_parent(&self) {
        let id = Uuid::new_v4();
        self.s.service.freeze(self.parent, id, "bb").await.unwrap();
        assert!(self.s.service.commit_move(id, "bb").await.unwrap());
    }
}

/// Attack: the parent is deleted while its subchat works in Full access.
#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_parents_full_access_ends_in_a_running_turn() {
    let p = full_pair(true).await;
    p.s.service.delete(p.parent).await.unwrap();
    p.asks_now().await;
}

/// Attack: it moves away, and later gets Full access on its new device.
#[tokio::test(flavor = "multi_thread")]
async fn a_moved_parents_full_access_ends_in_a_running_turn_for_good() {
    let p = full_pair(true).await;
    p.move_parent().await;
    p.asks_now().await;
    let (child, parent) = (p.child, p.parent);
    let state = ParentState {
        mode: Mode::FullAccess,
        until_ms: None,
        open: true,
        after: Mode::Ask,
        archived: false,
        restricted: false,
    };
    p.s.store
        .write(move |ctx| subchats::heard(ctx, child, parent, "bb", &state, true))
        .await
        .unwrap();
    assert_eq!(p.s.chat(p.child).mode, Mode::Ask, "it came back by itself");
}

/// Nothing is left for the timer that ends Full access.
#[tokio::test(flavor = "multi_thread")]
async fn a_moved_parent_leaves_no_full_access_to_end() {
    let p = full_pair(false).await;
    p.move_parent().await;
    assert_eq!(p.s.service.next_full_access_end().await, None);
}

/// Attack: the parent goes to Pi, whose Full access is another one (D31).
#[tokio::test(flavor = "multi_thread")]
async fn a_parent_that_switches_its_agent_takes_full_access_along() {
    let p = full_pair(true).await;
    p.s.service
        .set_agent(p.parent, AgentKind::Pi, "", "")
        .await
        .unwrap();
    assert_eq!(p.s.chat(p.parent).mode, Mode::Ask);
    p.asks_now().await;
}

/// The same switch, picked while the parent's turn runs: it counts from the
/// parent's next turn on.
#[tokio::test(flavor = "multi_thread")]
async fn a_switch_at_the_parents_next_turn_takes_full_access_along() {
    let p = pair(Mode::Ask).await;
    p.s.service.set_full_access(p.parent, true).await.unwrap();
    p.s.service.set_full_access(p.child, true).await.unwrap();
    p.s.service
        .set_agent(p.parent, AgentKind::Pi, "", "")
        .await
        .unwrap();
    assert_eq!(p.s.chat(p.parent).mode, Mode::FullAccess, "still its turn");
    p.stop_parent().await;
    // Whether Pi itself starts here doesn't matter.
    let _ = p.s.service.send(p.parent, "Go on").await;
    poll("the switch", || p.s.chat(p.parent).mode == Mode::Ask).await;
    p.asks_now().await;
}

/// And by "Continue with", where the parent stopped.
#[tokio::test(flavor = "multi_thread")]
async fn a_parent_that_continues_with_pi_takes_full_access_along() {
    let p = full_pair(true).await;
    let seq = p.s.chat(p.parent).rows;
    let _ =
        p.s.service
            .continue_with(p.parent, seq, AgentKind::Pi)
            .await;
    poll("the switch", || p.s.chat(p.parent).mode == Mode::Ask).await;
    p.asks_now().await;
}

/// A report written while the parent moves goes to its new device.
#[tokio::test(flavor = "multi_thread")]
async fn a_report_during_a_move_follows_the_parent() {
    let p = full_pair(true).await;
    let id = Uuid::new_v4();
    p.s.service.freeze(p.parent, id, "bb").await.unwrap();
    p.says("Done");
    p.ends(TurnOutcome::Completed).await;
    assert!(p.s.service.commit_move(id, "bb").await.unwrap());
    let posts = p.s.store.read(subchats::posts).unwrap();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].device.as_deref(), Some("bb"));
}

/// A message that is too long never arrives and holds back the next.
#[tokio::test(flavor = "multi_thread")]
async fn the_longest_report_still_fits_a_message() {
    let p = pair(Mode::Ask).await;
    for n in 0..20 {
        let path = format!("/w/{}/{n:02}.rs", "a".repeat(200));
        p.agent.emit(AgentEvent::ToolStarted {
            call: format!("c{n}"),
            name: "Edit".into(),
            input: json!({ "file_path": path }),
        });
        p.agent.emit(AgentEvent::ToolFinished {
            call: format!("c{n}"),
            status: ToolStatus::Succeeded,
            output: json!(""),
        });
    }
    p.says(&"y".repeat(9000));
    p.ends(TurnOutcome::Completed).await;
    let report = p.reports().remove(0);
    assert!(report.draft.text.contains("Changed files"));
    assert!(report.draft.text.contains("aitvaras_read_project_chat"));
    assert!(report.draft.valid(report.source));
}

/// A subchat proposes through its parent. Once that is deleted nobody would
/// see it, so the next launch says that it can't propose.
#[tokio::test(flavor = "multi_thread")]
async fn a_subchat_proposes_only_while_it_has_a_parent() {
    for deleted in [false, true] {
        let p = pair(Mode::Ask).await;
        p.ends(TurnOutcome::Completed).await;
        if deleted {
            p.s.service.stop_all(p.parent).await.unwrap();
            p.s.wait_until("the parent ends", |s| {
                (!s.chat(p.parent).status.is_active()).then_some(())
            })
            .await;
            p.s.service.delete(p.parent).await.unwrap();
        }
        let fake = Arc::new(FakeLauncher::default());
        let s = p.s.restart(fake.clone()).await;
        s.service.send(p.child, "go on").await.unwrap();
        s.wait_until("the child's agent", |_| {
            (!fake.proposes.lock().unwrap().is_empty()).then_some(())
        })
        .await;
        assert_eq!(s.chat(p.child).parent.is_none(), deleted);
        // The parent, woken by the report, launches too.
        let proposes = fake.proposes.lock().unwrap().clone();
        assert!(proposes.iter().all(|proposes| *proposes != deleted));
    }
}

/// An agent that stayed up between turns doesn't keep the tool either.
#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_agent_loses_the_proposal_tool_with_its_parent() {
    let p = pair(Mode::Ask).await;
    p.ends(TurnOutcome::Completed).await;
    // Launched as a subchat, and it waits.
    let before = p.fake.launched();
    p.s.service.send(p.child, "go on").await.unwrap();
    poll("the subchat's agent", || p.fake.launched() > before).await;
    assert_eq!(p.fake.proposes.lock().unwrap().last(), Some(&true));
    let agent = p.fake.latest();
    common::wait_sent(&agent, 1).await;
    agent.emit(turn_ended(TurnOutcome::Completed));
    p.s.wait_until("its turn ends", |s| {
        (!s.chat(p.child).status.is_active()).then_some(())
    })
    .await;
    p.s.service.stop_all(p.parent).await.unwrap();
    p.s.wait_until("the parent ends", |s| {
        (!s.chat(p.parent).status.is_active()).then_some(())
    })
    .await;
    p.s.service.delete(p.parent).await.unwrap();
    p.s.service.send(p.child, "go on").await.unwrap();
    p.s.wait_until("a new agent", |_| {
        (p.fake.proposes.lock().unwrap().last() == Some(&false)).then_some(())
    })
    .await;
}

/// A refused "New subchat" stores nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_new_subchat_leaves_no_chat() {
    let p = pair(Mode::Ask).await;
    let parent = p.parent;
    p.s.store
        .write(move |ctx| aitvaras_store::restricted::restrict(ctx, parent))
        .await
        .unwrap();
    let options = aitvaras_chat::StartOptions {
        parent: Some(parent),
        ..Default::default()
    };
    let started =
        p.s.service
            .start_chat_with(ProjectId::GENERAL, AgentKind::Claude, "Secret", options)
            .await;
    assert!(started.is_err(), "{started:?}");
    let here = p.s.store.read(move |c| subchats::here(c, parent)).unwrap();
    assert_eq!(here, [p.child]);
}

/// The user typed the first message of a "New subchat": they are there, so
/// its report wakes nobody. A brief is the parent's.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_brief_of_the_parent_wakes_it() {
    for (by_user, kind) in [(true, Kind::Info), (false, Kind::Request)] {
        let p = pair(Mode::Ask).await;
        let child = p.child;
        p.s.store
            .write(move |ctx| {
                let id = child.to_string().replace('-', "");
                let sql = format!("UPDATE chats SET user_started = {by_user} WHERE id = x'{id}'");
                ctx.conn().execute(&sql, ())?;
                Ok(())
            })
            .await
            .unwrap();
        p.says("Done");
        p.ends(TurnOutcome::Completed).await;
        assert_eq!(p.reports()[0].draft.kind, kind, "{by_user}");
    }
}

/// Add an Hour in the parent counts for the running turn of its subchat too.
#[tokio::test(flavor = "multi_thread")]
async fn an_hour_more_in_the_parent_reaches_a_running_subchat() {
    let p = pair(Mode::Ask).await;
    p.s.service.set_full_access(p.parent, false).await.unwrap();
    p.s.service.set_mode(p.child, Mode::Auto).await.unwrap();
    let first = p.s.chat(p.parent).full_access_until_ms.unwrap();
    p.s.service.add_full_access_hour(p.parent).await.unwrap();
    p.s.clock.advance_ms(first - p.s.store.now_ms() + 1);
    p.ask("late");
    poll("an answer", || p.allowed("late") == Some(true)).await;
}

// MARK: After a network outage (chat.md)

/// The turn that goes on by itself, in the agent's new process.
async fn went_on(p: &mut Pair, launches: usize) {
    let fake = p.fake.clone();
    p.s.wait_until("the turn that goes on", |s| {
        (fake.launched() == launches
            && !fake.latest().sent().is_empty()
            && s.chat(p.child).status == ChatStatus::Running)
            .then_some(())
    })
    .await;
    p.agent = fake.latest();
}

/// A subchat at work on a device with a network. Its parent has no turn.
async fn outage_pair(mode: Mode) -> (Pair, Arc<FakeNetwork>) {
    let p = pair(mode).await;
    p.fake.agents.lock().unwrap()[0].emit(turn_ended(TurnOutcome::Completed));
    p.s.wait_until("the parent's end", |s| {
        (!s.chat(p.parent).status.is_active()).then_some(())
    })
    .await;
    let network = watched(&p.s);
    (p, network)
}

fn model(id: &str) -> aitvaras_agents::ModelInfo {
    aitvaras_agents::ModelInfo {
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

fn offline() -> TurnOutcome {
    TurnOutcome::Failed(FailureKind::Offline)
}

/// Neither the silent turn nor the one that failed says anything to the
/// parent; the one that goes on wakes it, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_subchat_that_goes_on_after_an_outage_reports_once() {
    for fails in [false, true] {
        let (mut p, network) = outage_pair(Mode::Ask).await;
        network.set(0);
        tokio::time::sleep(WINDOW).await;
        if fails {
            p.ends(offline()).await;
        }
        network.set(1);
        went_on(&mut p, 3).await;
        assert_eq!(p.reports(), [], "{fails}");
        p.says("Three tables.");
        p.ends(TurnOutcome::Completed).await;
        let reports = p.reports();
        assert_eq!(reports.len(), 1, "{fails}: {reports:?}");
        assert_eq!(outcome(&reports[0]), Some(Outcome::Finished));
        assert_eq!(reports[0].draft.kind, Kind::Request, "it wakes the parent");
        // The parent has no turn, so nothing restarted it.
        let texts = p.fake.agents.lock().unwrap()[0].sent();
        assert_eq!(texts.len(), 1, "{texts:?}");
    }
}

/// The parent's limits hold for the turn that goes on, also what changed
/// while the subchat was offline.
#[tokio::test(flavor = "multi_thread")]
async fn a_subchat_goes_on_with_what_its_parent_allows_then() {
    let (mut p, network) = outage_pair(Mode::FullAccess).await;
    network.set(0);
    tokio::time::sleep(WINDOW).await;
    p.s.service.set_mode(p.parent, Mode::Ask).await.unwrap();
    network.set(1);
    went_on(&mut p, 3).await;
    assert_eq!(p.s.chat(p.child).mode, Mode::Ask);
    p.ask("late");
    p.s.pending_card().await;
    assert_eq!(p.allowed("late"), None);
}

/// It waits for the network and doesn't go on after all: the parent hears
/// why, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_subchat_that_stays_offline_is_reported_at_the_end() {
    // The user stops it.
    let (p, network) = outage_pair(Mode::Ask).await;
    network.set(0);
    tokio::time::sleep(WINDOW).await;
    p.ends(offline()).await;
    assert_eq!(p.reports(), []);
    p.s.service.stop(p.child).await.unwrap();
    let ends: Vec<_> = p.reports().iter().map(outcome).collect();
    assert_eq!(ends, [Some(Outcome::Stopped)]);

    // The app quits.
    let (p, network) = outage_pair(Mode::Ask).await;
    network.set(0);
    tokio::time::sleep(WINDOW).await;
    p.ends(offline()).await;
    let s = p.s.restart(Arc::new(FakeLauncher::default())).await;
    let after = reports(&s);
    assert_eq!(after.len(), 1, "{after:?}");
    assert_eq!(outcome(&after[0]), Some(Outcome::Failed));
    assert_eq!(after[0].draft.kind, Kind::Request);
    let s = s.restart(Arc::new(FakeLauncher::default())).await;
    assert_eq!(reports(&s), after);
}

/// After the last try only the user goes on, so the parent has to know.
#[tokio::test(flavor = "multi_thread")]
async fn a_subchat_that_gives_up_after_an_outage_is_reported() {
    for fails in [false, true] {
        let (mut p, network) = outage_pair(Mode::Ask).await;
        network.outage().await;
        for launches in 3..6 {
            if fails && launches > 3 {
                p.ends(offline()).await;
            }
            went_on(&mut p, launches).await;
            assert_eq!(p.reports(), [], "{fails} {launches}");
        }
        if fails {
            p.ends(offline()).await;
        }
        p.s.wait_until("the report", |s| (!reports(s).is_empty()).then_some(()))
            .await;
        tokio::time::sleep(WINDOW).await;
        let ends: Vec<_> = p.reports().iter().map(outcome).collect();
        let expected = if fails {
            Outcome::Failed
        } else {
            Outcome::Silent
        };
        assert_eq!(ends, [Some(expected)]);
        assert_eq!(p.reports()[0].draft.kind, Kind::Request);
    }
}

/// A subchat that waits for its parent's answer isn't silent, and a parent
/// between its turns isn't either.
#[tokio::test(flavor = "multi_thread")]
async fn an_outage_restarts_nobody_who_waits_for_the_other() {
    let (p, network) = outage_pair(Mode::Ask).await;
    p.question("q");
    let service = p.s.service.clone();
    poll("the question", || {
        !service.live(p.child).open_requests.is_empty()
    })
    .await;
    network.outage().await;
    tokio::time::sleep(WINDOW * 4).await;
    assert_eq!(p.fake.launched(), 2);
    assert!(p.s.service.live(p.child).stuck.is_none());
    assert!(p.s.service.live(p.parent).stuck.is_none());
    assert_eq!(
        p.s.store
            .read(|c| subchats::asks(c, p.child))
            .unwrap()
            .len(),
        1
    );
}

/// "Continue" goes on with the parent's turn, so its result wakes the parent;
/// a turn of the user's own stays the user's.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_goes_on_counts_like_the_one_before() {
    let mut p = pair(Mode::Ask).await;
    let sent = async |p: &mut Pair, text: &str| {
        let fake = p.fake.clone();
        p.s.wait_until("the message", |s| {
            let sent = fake.latest().sent();
            (sent.last().is_some_and(|last| last.contains(text))
                && s.chat(p.child).status == ChatStatus::Running)
                .then_some(())
        })
        .await;
        p.agent = fake.latest();
    };
    p.ends(TurnOutcome::UsageLimit {
        resets_at: None,
        limit: None,
    })
    .await;
    let last = p.s.chat(p.child).rows;
    p.s.service.continue_turn(p.child, last).await.unwrap();
    sent(&mut p, aitvaras_chat::CONTINUE_TEXT).await;
    p.ends(TurnOutcome::Completed).await;
    p.s.service.send(p.child, "And now?").await.unwrap();
    sent(&mut p, "And now?").await;
    p.ends(offline()).await;
    let last = p.s.chat(p.child).rows;
    p.s.service.continue_turn(p.child, last).await.unwrap();
    sent(&mut p, aitvaras_chat::CONTINUE_TEXT).await;
    p.ends(TurnOutcome::Completed).await;
    let kinds: Vec<_> = p.reports().iter().map(|m| m.draft.kind).collect();
    assert_eq!(kinds, [Kind::Info, Kind::Request, Kind::Info, Kind::Info]);
}

/// The app quits during a turn the user started in a subchat: neither that
/// nor the turn that goes on with it wakes the parent.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_of_the_users_own_stays_theirs_after_a_restart() {
    let p = pair(Mode::Ask).await;
    p.ends(TurnOutcome::Completed).await;
    p.s.service.send(p.child, "And now?").await.unwrap();
    p.s.wait_until("the turn", |s| {
        (s.chat(p.child).status == ChatStatus::Running).then_some(())
    })
    .await;
    let s = p.s.restart(Arc::new(FakeLauncher::default())).await;
    let kinds: Vec<_> = reports(&s).iter().map(|m| m.draft.kind).collect();
    assert_eq!(kinds, [Kind::Request, Kind::Info]);
}

/// A hung CLI is restarted after an outage; the user's Stop comes meanwhile
/// and is the one thing the parent hears.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_during_a_hung_restart_is_reported_once() {
    let (p, network) = outage_pair(Mode::Ask).await;
    p.agent.hangs_interrupt.store(true, SeqCst);
    network.outage().await;
    p.s.wait_until("our stop", |s| {
        s.chat(p.child).automation_paused.then_some(())
    })
    .await;
    let (service, child) = (p.s.service.clone(), p.child);
    let stop = tokio::spawn(async move { service.stop(child).await });
    p.s.wait_until("the report", |s| (!reports(s).is_empty()).then_some(()))
        .await;
    let _ = stop.await.unwrap();
    tokio::time::sleep(WINDOW).await;
    let ends: Vec<_> = p.reports().iter().map(outcome).collect();
    assert_eq!(ends, [Some(Outcome::Stopped)]);
    assert_eq!(p.fake.launched(), 2, "it didn't go on");
}

/// The user stops and continues a hung subchat: only the turn that goes on
/// reports.
#[tokio::test(flavor = "multi_thread")]
async fn stop_and_continue_reports_once() {
    let mut p = pair(Mode::Ask).await;
    p.s.service.set_quiet_after(Duration::from_millis(200));
    p.agent.emit(AgentEvent::TextDelta {
        item: None,
        text: "a".into(),
    });
    poll("silence", || p.s.service.live(p.child).stuck.is_some()).await;
    p.agent.hangs_interrupt.store(true, SeqCst);
    let (service, child) = (p.s.service.clone(), p.child);
    let call = tokio::spawn(async move { service.stop_and_continue(child).await });
    went_on(&mut p, 3).await;
    call.await.unwrap().unwrap();
    p.ends(TurnOutcome::Completed).await;
    let mut ends: Vec<_> = p.reports().iter().map(outcome).collect();
    // That it was silent may have been said before.
    ends.retain(|outcome| *outcome != Some(Outcome::Silent));
    assert_eq!(ends, [Some(Outcome::Finished)]);
}

/// Offline, and its next agent needs an answer at the handover card first:
/// nothing goes on until then, so the parent hears of the failed turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_subchat_that_waits_at_a_handover_card_is_reported() {
    let (p, network) = outage_pair(Mode::Ask).await;
    *p.fake.models.lock().unwrap() = vec![model("m-1")];
    for kind in [AgentKind::Claude, AgentKind::Codex] {
        p.s.service.refresh_models(kind, false).await.unwrap();
    }
    p.s.store
        .write(|ctx| aitvaras_store::backends::save_window(ctx, "codex", "m-1", 2_000))
        .await
        .unwrap();
    p.says(&"y".repeat(9_000));
    network.set(0);
    tokio::time::sleep(WINDOW).await;
    p.ends(offline()).await;
    p.s.service
        .set_agent(p.child, AgentKind::Codex, "m-1", "")
        .await
        .unwrap();
    assert_eq!(p.reports(), []);
    network.set(1);
    p.s.wait_until("the card", |s| {
        (s.chat(p.child).status == ChatStatus::NeedsYou).then_some(())
    })
    .await;
    p.s.wait_until("the report", |s| (!reports(s).is_empty()).then_some(()))
        .await;
    let ends: Vec<_> = p.reports().iter().map(outcome).collect();
    assert_eq!(ends, [Some(Outcome::Failed)]);
}

/// The database as a crash leaves it: copied while the turn runs, opened by a
/// new service. No orderly quit.
async fn crashed(p: &Pair) -> common::Setup {
    let dir = tempfile::tempdir().unwrap();
    for file in ["core.sqlite", "core.sqlite-wal"] {
        let from = p.s.dir.path().join(file);
        if from.exists() {
            std::fs::copy(from, dir.path().join(file)).unwrap();
        }
    }
    let store = common::open_store_at(dir.path(), p.s.ids.clone(), p.s.clock.clone());
    common::reopen(
        store,
        p.s.ids.clone(),
        p.s.inputs.clone(),
        dir,
        Arc::new(FakeLauncher::default()),
    )
    .await
}

/// The turn's record is stored.
async fn recorded(p: &Pair) {
    p.s.wait_until("the turn's record", |s| {
        s.store
            .read(|c| aitvaras_store::chats::edit_audit(c, p.child))
            .unwrap()
            .map(|_| ())
    })
    .await;
}

/// A crash in the user's own turn doesn't wake the parent.
#[tokio::test(flavor = "multi_thread")]
async fn a_crash_in_the_users_turn() {
    let p = pair(Mode::Ask).await;
    p.ends(TurnOutcome::Completed).await;
    p.s.service.send(p.child, "And now?").await.unwrap();
    p.s.wait_until("the turn", |s| {
        (s.chat(p.child).status == ChatStatus::Running).then_some(())
    })
    .await;
    recorded(&p).await;
    let s = crashed(&p).await;
    let kinds: Vec<_> = reports(&s).iter().map(|m| m.draft.kind).collect();
    assert_eq!(kinds, [Kind::Request, Kind::Info]);
}

/// A crash in the brief's turn wakes the parent.
#[tokio::test(flavor = "multi_thread")]
async fn a_crash_in_the_brief() {
    let p = pair(Mode::Ask).await;
    recorded(&p).await;
    let s = crashed(&p).await;
    let kinds: Vec<_> = reports(&s).iter().map(|m| m.draft.kind).collect();
    assert_eq!(kinds, [Kind::Request]);
    let s = s.restart(Arc::new(FakeLauncher::default())).await;
    assert_eq!(reports(&s).len(), 1);
}

/// The hung agent answers our stop with its lost connection: that isn't the
/// end of the turn for the parent, which hears of the one that goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_failure_during_our_own_restart_isnt_reported() {
    let (mut p, network) = outage_pair(Mode::Ask).await;
    p.agent.hangs_interrupt.store(true, SeqCst);
    network.outage().await;
    poll("our stop", || p.agent.interrupted.load(SeqCst)).await;
    // The turn that goes on is silent, too, and a slow device must not take
    // it for lost before the test ends it.
    p.s.service.set_reconnect_after(Duration::from_secs(600));
    p.agent.emit(turn_ended(offline()));
    went_on(&mut p, 3).await;
    p.ends(TurnOutcome::Completed).await;
    let ends: Vec<_> = p.reports().iter().map(outcome).collect();
    assert_eq!(ends, [Some(Outcome::Finished)]);
}

/// The hung agent answers "Stop and continue" with a usage limit, which
/// doesn't wake the parent there either.
#[tokio::test(flavor = "multi_thread")]
async fn a_usage_limit_during_stop_and_continue_doesnt_wake_the_parent() {
    let p = pair(Mode::Ask).await;
    p.s.service.set_quiet_after(Duration::from_millis(200));
    p.agent.emit(AgentEvent::TextDelta {
        item: None,
        text: "a".into(),
    });
    poll("silence", || p.s.service.live(p.child).stuck.is_some()).await;
    p.agent.hangs_interrupt.store(true, SeqCst);
    let (service, child) = (p.s.service.clone(), p.child);
    let call = tokio::spawn(async move { service.stop_and_continue(child).await });
    poll("our stop", || p.agent.interrupted.load(SeqCst)).await;
    p.ends(TurnOutcome::UsageLimit {
        resets_at: None,
        limit: None,
    })
    .await;
    call.await.unwrap().unwrap();
    let mut all: Vec<_> = p
        .reports()
        .iter()
        .map(|message| (outcome(message), message.draft.kind))
        .collect();
    // That it was silent may have been said before.
    all.retain(|(outcome, _)| *outcome != Some(Outcome::Silent));
    assert_eq!(all, [(Some(Outcome::UsageLimit), Kind::Info)]);
}

/// The parent answers a question, or passes it on, the moment it has it: the
/// question is open here by then, so it is answered or the user's.
#[tokio::test(flavor = "multi_thread")]
async fn a_parent_as_fast_as_can_be_finds_the_question() {
    let p = pair(Mode::Ask).await;
    let child = p.child;
    for round in 0..40 {
        p.question(&format!("q{round}"));
        let (store, service) = (p.s.store.clone(), p.s.service.clone());
        // Not woken by the store: that would be later than a parent can be.
        let (ask, open) = tokio::task::spawn_blocking(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            loop {
                let asks = store.read(|c| subchats::asks(c, child)).unwrap();
                if let Some(ask) = asks.first() {
                    let live = service.live(child).open_requests;
                    break (ask.ask, live.iter().any(|r| r.with_parent == Some(ask.ask)));
                }
                assert!(std::time::Instant::now() < deadline, "no question");
            }
        })
        .await
        .unwrap();
        assert!(open, "{round}: the question isn't open yet");
        if round % 2 == 0 {
            let answers = ["This one".to_owned()];
            let given =
                p.s.service
                    .parent_answers(child, ask, &answers, false)
                    .await;
            assert!(given.unwrap(), "{round}");
        } else {
            p.s.service.ask_user(child, ask).await.unwrap();
            assert_eq!(p.s.chat(child).status, ChatStatus::NeedsYou, "{round}");
            p.agent.emit(AgentEvent::RequestResolved {
                id: RequestId(format!("q{round}")),
            });
        }
        p.s.wait_until("the turn goes on", |s| {
            (s.chat(child).status == ChatStatus::Running
                && s.service.live(child).open_requests.is_empty())
            .then_some(())
        })
        .await;
    }
}

/// "Waiting for a subchat" counts only a running turn whose end wakes the
/// parent, by the rule its report goes by.
#[tokio::test]
async fn only_the_parents_own_turn_wakes_it() {
    use aitvaras_agents::WakeReason;
    use aitvaras_agents::transcript::{Marker, Row};
    use aitvaras_store::chats;

    let p = pair(Mode::Ask).await;
    let child = p.child;
    let wakes = || {
        let read = |c: &_| aitvaras_chat::wakes_parent(c, &chats::get(c, child)?.unwrap());
        p.s.store.read(read).unwrap()
    };
    assert!(wakes(), "the parent's brief");
    let audit = p.s.store.read(|c| chats::edit_audit(c, child)).unwrap();
    let audit: serde_json::Value = serde_json::from_str(&audit.unwrap()).unwrap();

    let user_started = async |on: u8| {
        let id = child.to_string().replace('-', "");
        let sql = format!("UPDATE chats SET user_started = {on} WHERE id = x'{id}'");
        p.s.store
            .write(move |ctx| Ok(ctx.conn().execute(&sql, ())?))
            .await
            .unwrap();
    };
    user_started(1).await;
    assert!(!wakes(), "the user wrote the first message");
    user_started(0).await;

    // A later turn that begins with `row`.
    let begins_with = async |row: Row| {
        let row = serde_json::to_string(&row).unwrap();
        let mut audit = audit.clone();
        p.s.store
            .write(move |ctx| {
                let first = chats::get(ctx.conn(), child)?.unwrap().rows + 1;
                audit["first_seq"] = json!(first);
                chats::write_rows(ctx, child, &[(first, row)])?;
                chats::set_edit_audit(ctx, child, Some(&audit.to_string()))
            })
            .await
            .unwrap();
    };
    begins_with(Row::Marker(Marker::Notice("A notice".into()))).await;
    assert!(!wakes(), "a turn that began with a notice");
    begins_with(Row::Marker(Marker::Autonomous(WakeReason::Wakeup))).await;
    assert!(wakes(), "a turn it started by itself");

    // One that goes on belongs to whoever the turn before belonged to.
    for own in [true, false] {
        let mut audit = audit.clone();
        audit["goes_on"] = json!(true);
        p.s.store
            .write(move |ctx| {
                subchats::parents_turn(ctx, child, Some(own))?;
                chats::set_edit_audit(ctx, child, Some(&audit.to_string()))
            })
            .await
            .unwrap();
        assert_eq!(wakes(), own, "goes on after the parent's turn: {own}");
    }

    p.ends(TurnOutcome::Completed).await;
    let again = audit.to_string();
    p.s.store
        .write(move |ctx| chats::set_edit_audit(ctx, child, Some(&again)))
        .await
        .unwrap();
    assert!(!wakes(), "nothing runs");
}

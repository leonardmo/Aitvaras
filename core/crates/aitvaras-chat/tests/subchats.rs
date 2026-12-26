//! Subchats in the service (#595): the parent's cap on a running turn, and
//! the reports that wait for the parent.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use aitvaras_agents::{
    AgentEvent, AgentKind, Answer, FailureKind, RequestId, RequestKind, Role, TurnOutcome,
};
use aitvaras_model::conversation::{Kind, Message, Outcome, Topic};
use aitvaras_model::{ChatId, Mode, ProjectId};
use aitvaras_store::chats::ChatStatus;
use aitvaras_store::subchats::{self, Post};
use aitvaras_testkit::agent::turn_ended;
use common::{FakeAgent, FakeLauncher, Setup, poll, setup};
use serde_json::json;

struct Pair {
    s: Setup,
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
            subchats::record(ctx, parent, child, None)?;
            subchats::attach(ctx, child, parent, None, None)
        })
        .await
        .unwrap();
    let agent = fake.latest();
    Pair {
        s,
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
    p.ends(TurnOutcome::UsageLimit { resets_at: None }).await;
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

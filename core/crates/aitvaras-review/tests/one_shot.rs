//! The reviewer through a one-shot agent run (D33): the answer comes from
//! the agent's final message, and every way the run goes wrong blocks.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use aitvaras_agents::{Agent, AgentEvent, FailureKind, Role, TurnOutcome};
use aitvaras_model::CommandWarning;
use aitvaras_review::agent::{OneShot, answer};
use aitvaras_review::{AskError, Call, Model, ReviewInput, Reviewer, Verdict};
use aitvaras_testkit::agent::{FakeAgent, turn_ended};

fn message(text: &str, commentary: bool) -> AgentEvent {
    AgentEvent::Message {
        item: "m".into(),
        role: Role::Assistant,
        text: text.into(),
        input: None,
        commentary,
    }
}

#[tokio::test]
async fn the_final_message_is_the_answer() {
    let agent = FakeAgent::new();
    agent.emit(message("thinking about it", true));
    agent.emit(message("ALLOW", false));
    agent.end_turn();
    assert_eq!(
        answer(agent.as_ref(), "cat @secret.txt".into())
            .await
            .unwrap(),
        "ALLOW"
    );
    // Sent as written, and no `@` in it names a file the CLI would attach:
    // the call in the prompt must never bring a project file in (D33).
    assert_eq!(agent.sent(), ["cat @\u{200B}secret.txt"]);
    assert_eq!(*agent.literal.lock().unwrap(), [true]);
}

#[tokio::test]
async fn a_run_that_goes_wrong_is_an_error() {
    let cases: Vec<Vec<AgentEvent>> = vec![
        // No answer at all.
        vec![turn_ended(TurnOutcome::Completed)],
        // Only progress text.
        vec![message("looking", true), turn_ended(TurnOutcome::Completed)],
        // A tool, which a one-shot run never gets.
        vec![
            AgentEvent::ToolStarted {
                call: "c".into(),
                name: "Bash".into(),
                input: serde_json::json!({}),
            },
            message("ALLOW", false),
            turn_ended(TurnOutcome::Completed),
        ],
        // Usage limit, failure, interruption, exit.
        vec![
            message("ALLOW", false),
            turn_ended(TurnOutcome::UsageLimit {
                resets_at: None,
                limit: None,
            }),
        ],
        vec![
            message("ALLOW", false),
            turn_ended(TurnOutcome::Failed(FailureKind::Crashed)),
        ],
        vec![
            message("ALLOW", false),
            turn_ended(TurnOutcome::Interrupted),
        ],
        vec![
            message("ALLOW", false),
            AgentEvent::Exited { failure: None },
        ],
    ];
    for (i, events) in cases.into_iter().enumerate() {
        let agent = FakeAgent::new();
        for event in events {
            agent.emit(event);
        }
        assert!(
            answer(agent.as_ref(), "p".into()).await.is_err(),
            "case {i}"
        );
    }
}

#[tokio::test]
async fn each_stage_is_a_fresh_run_that_is_shut_down() {
    let agents: Arc<std::sync::Mutex<Vec<Arc<FakeAgent>>>> = Arc::default();
    let launched = agents.clone();
    let model = OneShot::new(Box::new(move || {
        let launched = launched.clone();
        Box::pin(async move {
            let agent = FakeAgent::new();
            // The first stage flags it; the second can't be parsed.
            let first = launched.lock().unwrap().is_empty();
            agent.emit(message(
                if first { "BLOCK" } else { "VERDICT x: ALLOW" },
                false,
            ));
            agent.end_turn();
            launched.lock().unwrap().push(agent.clone());
            Ok(agent as Arc<dyn Agent>)
        })
    }));
    let input = ReviewInput {
        user_messages: vec!["Tidy up".into()],
        earlier_messages: 0,
        project: None,
        call: Call::Command {
            command: "rm -rf ~".into(),
            cwd: None,
            warnings: vec![CommandWarning::DeletesFiles],
            hosts: vec![],
        },
    };
    let review = Reviewer::new(model).review(&input, &|_| {}).await;
    assert!(!review.verdict.is_allow());
    let agents = agents.lock().unwrap();
    assert_eq!(agents.len(), 2);
    assert!(agents.iter().all(|a| a.shut_down.load(Ordering::SeqCst)));
    // The prompt carries the user's request and the fenced call.
    assert!(agents[0].sent()[0].contains("- Tidy up"));
    assert!(agents[0].sent()[0].contains("rm -rf ~"));
}

/// A review that times out mid-turn still shuts its run down.
#[tokio::test]
async fn a_run_cut_off_by_the_timeout_is_shut_down() {
    let agent = FakeAgent::new();
    let launched = agent.clone();
    // The run never answers.
    let model = OneShot::new(Box::new(move || {
        let agent = launched.clone();
        Box::pin(async move { Ok(agent as Arc<dyn Agent>) })
    }));
    let review = Reviewer::new(model)
        .with_timeout(std::time::Duration::from_millis(50))
        .review(&ReviewInput::default(), &|_| {})
        .await;
    assert!(!review.verdict.is_allow());
    for _ in 0..100 {
        if agent.shut_down.load(Ordering::SeqCst) {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the cut-off run was never shut down");
}

#[tokio::test]
async fn a_launch_that_fails_blocks() {
    let model = OneShot::new(Box::new(|| {
        Box::pin(async { Err(AskError("not signed in".into())) })
    }));
    assert!(model.ask("p".into()).await.is_err());
    let review = Reviewer::new(model)
        .review(&ReviewInput::default(), &|_| {})
        .await;
    assert!(
        matches!(review.verdict, Verdict::Block { reason } if reason.contains("not signed in"))
    );
}

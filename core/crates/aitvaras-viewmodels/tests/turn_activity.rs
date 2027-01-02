//! The activity panel through the whole core: agent events in, the panel
//! on the message that started the turn out.
#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_agents::{
    AgentEvent, PlanStep, Role, StepStatus, ToolStatus, TurnOrigin, TurnOutcome,
};
use aitvaras_model::ProjectId;
use aitvaras_viewmodels::{
    ActivityKind, ActivityStepState, ChatAgent, ReviewState, TranscriptLive, TurnAction,
    TurnActivity, TurnPhase, WindowRequest,
};
use common::chat::{Transcript, TranscriptMirror, open_chats};

fn panel(window: &Transcript) -> Option<TurnActivity> {
    window.rows.first().and_then(|row| row.activity.clone())
}

fn tool(call: &str) -> [AgentEvent; 2] {
    [
        AgentEvent::ToolStarted {
            call: call.into(),
            name: "Bash".into(),
            input: serde_json::json!({ "command": call }),
        },
        AgentEvent::ToolFinished {
            call: call.into(),
            status: ToolStatus::Succeeded,
            output: "ok".into(),
        },
    ]
}

fn says(text: &str, commentary: bool) -> AgentEvent {
    AgentEvent::Message {
        item: text.into(),
        role: Role::Assistant,
        text: text.into(),
        input: None,
        commentary,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turns_work_shows_in_one_panel() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&ProjectId::GENERAL.to_string(), ChatAgent::Codex, "Fix it")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, WindowRequest::Tail { rows: 20 }, mirror.clone())
        .unwrap();
    let until = async |check: &dyn Fn(&Transcript) -> bool| {
        mirror.deliveries.until(|| check(&mirror.window())).await;
    };

    // Before the first call: the pill, with the thinking.
    agent.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::User,
    });
    agent.emit(AgentEvent::ThinkingDelta {
        item: None,
        text: "Where does it fail?".into(),
    });
    until(&|w| panel(w).is_some_and(|p| p.thinking.as_deref() == Some("Where does it fail?")))
        .await;
    let pill = panel(&mirror.window()).unwrap();
    assert_eq!((pill.phase, pill.panel), (TurnPhase::Working, false));

    let step = |status| AgentEvent::PlanUpdated {
        steps: vec![PlanStep {
            text: "Find the cause".into(),
            status,
        }],
    };
    agent.emit(step(StepStatus::InProgress));
    agent.emit(says("Running the tests to see what fails.", true));
    for event in tool("make test") {
        agent.emit(event);
    }
    // A sentence streaming after a call goes into the panel right away.
    agent.emit(AgentEvent::TextDelta {
        item: None,
        text: "Reading the log".into(),
    });
    until(&|w| panel(w).is_some_and(|p| p.narration.as_deref() == Some("Reading the log"))).await;
    let working = panel(&mirror.window()).unwrap();
    assert!(working.panel);
    assert_eq!(working.thinking, None);
    assert_eq!(working.steps[0].state, ActivityStepState::Active);
    assert!(mirror.window().streaming.is_none(), "not shown twice");
    let kinds: Vec<_> = working.entries.iter().map(|e| e.kind).collect();
    assert_eq!(kinds, [ActivityKind::Narration, ActivityKind::Terminal]);

    // Aitvaras's own list: the call itself is no entry of the panel.
    agent.emit(step(StepStatus::Completed));
    agent.emit(AgentEvent::ToolStarted {
        call: "steps".into(),
        name: "mcp__aitvaras__aitvaras_set_steps".into(),
        input: serde_json::json!({"steps": [{"text": "Find the cause", "status": "done"}]}),
    });
    agent.emit(AgentEvent::ToolFinished {
        call: "steps".into(),
        status: aitvaras_agents::ToolStatus::Succeeded,
        output: serde_json::json!("Shown."),
    });
    until(&|w| panel(w).is_some_and(|p| p.steps[0].state == ActivityStepState::Done)).await;
    assert_eq!(panel(&mirror.window()).unwrap().entries.len(), 2);
    agent.emit(says("It works now.\n\nIn short: fixed it.", false));
    agent.emit(AgentEvent::TurnEnded {
        inputs: Vec::new(),
        outcome: TurnOutcome::Completed,
        without_answer: false,
        fork_point: None,
    });
    until(&|w| panel(w).is_some_and(|p| p.phase == TurnPhase::Finished)).await;
    let window = mirror.window();
    let done = panel(&window).unwrap();
    assert_eq!(done.narration.as_deref(), Some("Fixed it."));
    assert_eq!(done.steps[0].state, ActivityStepState::Done);
    assert!(done.started_ms.is_some() && done.stopped_ms.is_some());
    let shown: Vec<_> = window.rows.iter().filter(|row| !row.grouped).collect();
    assert_eq!(shown.len(), 2, "the message and the answer");
    let answer = serde_json::to_string(&shown[1].item).unwrap();
    assert!(!answer.contains("In short") && answer.contains("It works now."));
}

/// From the reply to the screen: cut out of the answer, gone with the next
/// turn, and off in Settings.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn suggested_messages_show_below_the_last_answer_only() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&ProjectId::GENERAL.to_string(), ChatAgent::Codex, "Fix it")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, WindowRequest::Tail { rows: 20 }, mirror.clone())
        .unwrap();
    let shown = || {
        let live = mirror.window().live;
        live.map_or_else(Vec::new, |live| live.suggestions)
    };
    let answers = || {
        agent.emit(AgentEvent::TurnStarted {
            origin: TurnOrigin::User,
        });
        agent.emit(says(
            "Done.\n\nSuggested next messages:\n- Run it on the phone too",
            false,
        ));
    };
    answers();
    let ends = || {
        agent.emit(AgentEvent::TurnEnded {
            inputs: Vec::new(),
            outcome: TurnOutcome::Completed,
            without_answer: false,
            fork_point: None,
        });
    };
    mirror
        .deliveries
        .until(|| mirror.window().rows.len() == 2)
        .await;
    assert!(shown().is_empty(), "the turn still runs");
    ends();
    mirror.deliveries.until(|| !shown().is_empty()).await;
    assert_eq!(shown(), ["Run it on the phone too"]);
    let row = format!("{:?}", mirror.window().rows[1].item);
    assert!(row.contains("Done.") && !row.contains("uggested"), "{row}");

    let setting = aitvaras_model::settings::id::SUGGEST_MESSAGES;
    for on in [false, true] {
        core.store()
            .write(move |ctx| ctx.set_setting(setting, None, serde_json::json!(on)))
            .await
            .unwrap();
        mirror.deliveries.until(|| shown().is_empty() != on).await;
    }
    core.send_message(&chat, "Something else").await.unwrap();
    mirror.deliveries.until(|| shown().is_empty()).await;
}

/// From the click to the findings and back to the agent: the offer, the card
/// while it runs, what was found, and both gone once it is passed on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_review_shows_in_the_chat_it_is_about() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(
            &ProjectId::GENERAL.to_string(),
            ChatAgent::ClaudeCode,
            "Fix it",
        )
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, WindowRequest::Tail { rows: 20 }, mirror.clone())
        .unwrap();
    let until = async |check: &dyn Fn(&TranscriptLive) -> bool| {
        mirror
            .deliveries
            .until(|| mirror.window().live.is_some_and(|live| check(&live)))
            .await;
        mirror.window().live.unwrap()
    };
    let ends = || AgentEvent::TurnEnded {
        inputs: Vec::new(),
        outcome: TurnOutcome::Completed,
        without_answer: false,
        fork_point: None,
    };
    let edit = |file: &str| {
        [
            AgentEvent::ToolStarted {
                call: file.into(),
                name: "Write".into(),
                input: serde_json::json!({ "file_path": file }),
            },
            AgentEvent::ToolFinished {
                call: file.into(),
                status: ToolStatus::Succeeded,
                output: "ok".into(),
            },
        ]
    };
    for event in edit("a.rs") {
        agent.emit(event);
    }
    agent.emit(says("Done.", false));
    agent.emit(ends());
    let live = until(&|live| live.review_offer.is_some()).await;
    assert_eq!(live.review_offer.unwrap().blocked, None);
    assert_eq!(live.review, None);

    core.turn_action(&chat, TurnAction::StartReview)
        .await
        .unwrap();
    let live = until(&|live| live.review.is_some()).await;
    let card = live.review.unwrap();
    assert_eq!(card.state, ReviewState::Running);
    assert_eq!(card.by.as_deref(), Some("By Claude Code"));
    assert!(live.review_offer.is_none() && !card.can_fix);

    let reviewer = loop {
        let latest = c.launcher.latest().await;
        if !std::sync::Arc::ptr_eq(&latest, &agent) {
            break latest;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    reviewer.emit(says(
        "## Must fix\n- `a.rs:1`: is empty\n- a.rs:2: is missing\n\n## Questions\n- Is that all there is?",
        false,
    ));
    reviewer.emit(ends());
    let live = until(&|live| live.review.as_ref().is_some_and(|card| card.can_fix)).await;
    let card = live.review.unwrap();
    assert_eq!(card.state, ReviewState::Findings);
    assert_eq!(card.headline, "2 must fix, 1 question");
    let groups: Vec<_> = card
        .groups
        .iter()
        .map(|group| (group.title.as_str(), group.findings.len()))
        .collect();
    assert_eq!(groups, [("Must fix", 2), ("Questions", 1)]);
    assert!(live.review_offer.is_none(), "nothing new to look at");

    core.turn_action(&chat, TurnAction::FixReview)
        .await
        .unwrap();
    until(&|live| live.review.is_none()).await;
    mirror
        .deliveries
        .until(|| {
            let rows = format!("{:?}", mirror.window().rows);
            rows.contains("Findings from") && rows.contains("is missing")
        })
        .await;
    // What it changes now can be looked at again.
    for event in edit("b.rs") {
        agent.emit(event);
    }
    agent.emit(says("Fixed.", false));
    agent.emit(ends());
    until(&|live| live.review_offer.is_some()).await;
}

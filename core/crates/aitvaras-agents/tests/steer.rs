//! Messages into the running turn, per agent (chat.md, "A message into the
//! running turn"). What the CLIs do was tried with the real ones: Claude Code
//! says when it reads the message and goes on with an unread one by itself;
//! Codex sends the message back as an item of the turn.

#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use aitvaras_agents::claude::ClaudeAdapter;
use aitvaras_agents::codex::CodexAdapter;
use aitvaras_agents::launch::{LaunchSpec, Profile};
use aitvaras_agents::pi::PiAdapter;
use aitvaras_agents::{
    Agent, AgentEvent, InputId, PermissionPolicy, SessionStart, TurnInput, TurnOrigin, TurnOutcome,
};
use aitvaras_testkit::Sink;
use aitvaras_testkit::record::pi_access;
use serde_json::{Value, json};

const CWD: &str = "/tmp/project";

fn id(n: u128) -> InputId {
    InputId(uuid::Uuid::from_u128(n))
}

fn text(n: u128, text: &str) -> TurnInput {
    TurnInput::text(id(n), text)
}

/// Every event until nothing more comes (the clock is paused).
async fn events(agent: &dyn Agent) -> Vec<AgentEvent> {
    let mut events = Vec::new();
    let wait = std::time::Duration::from_secs(1);
    while let Ok(Some(event)) = tokio::time::timeout(wait, agent.next_event()).await {
        events.push(event);
    }
    events
}

fn accepted(events: &[AgentEvent], n: u128) -> bool {
    events.contains(&AgentEvent::InputAccepted { input: id(n) })
}

/// What the turn's end said it goes on with, and how it ended.
fn end(events: &[AgentEvent]) -> (Vec<InputId>, TurnOutcome) {
    let at = events
        .iter()
        .position(|event| matches!(event, AgentEvent::TurnEnded { .. }))
        .unwrap();
    let AgentEvent::TurnEnded { outcome, .. } = &events[at] else {
        unreachable!()
    };
    let carried = events[..at].iter().rev().find_map(|event| match event {
        AgentEvent::InputsCarried { inputs } => Some(inputs.clone()),
        _ => None,
    });
    (carried.unwrap_or_default(), outcome.clone())
}

// MARK: Claude Code

/// A Claude Code that reads only the first message by itself.
fn claude_sink(gives_back: bool) -> Arc<Sink> {
    let first = AtomicBool::new(true);
    Arc::new(Sink::new(move |frame| match frame["type"].as_str() {
        Some("control_request") => {
            let answer = match frame["request"]["subtype"].as_str() {
                Some("cancel_async_message") => json!({ "cancelled": gives_back }),
                _ => json!({ "commands": [{ "name": "review", "description": "" }] }),
            };
            vec![json!({ "type": "control_response", "response": {
                "subtype": "success", "request_id": frame["request_id"], "response": answer
            }})]
        }
        Some("user") if first.swap(false, Ordering::SeqCst) => vec![frame.clone()],
        _ => vec![],
    }))
}

async fn claude(sink: &Arc<Sink>) -> ClaudeAdapter {
    let agent = ClaudeAdapter::new(sink.clone(), CWD, None);
    agent.start(SessionStart::New).await.unwrap();
    agent
}

fn users(sink: &Sink) -> Vec<Value> {
    let sent = sink.sent();
    sent.into_iter().filter(|f| f["type"] == "user").collect()
}

fn controls(sink: &Sink) -> Vec<String> {
    sink.sent()
        .iter()
        .filter_map(|f| f["request"]["subtype"].as_str().map(String::from))
        .collect()
}

fn claude_result() -> Value {
    json!({ "type": "result", "subtype": "success", "is_error": false, "result": "done" })
}

#[tokio::test(start_paused = true)]
async fn claude_says_when_it_reads_the_message() {
    let sink = claude_sink(true);
    let agent = claude(&sink).await;
    assert!(
        agent.steer(text(9, "too early")).await.is_err(),
        "no turn runs"
    );
    agent.send(text(1, "go")).await.unwrap();
    assert!(accepted(&events(&agent).await, 1));
    agent.steer(text(2, "also this")).await.unwrap();
    assert!(events(&agent).await.is_empty(), "given, not read");
    let frame = users(&sink).pop().unwrap();
    assert_eq!(users(&sink).len(), 2, "nothing went out without a turn");

    sink.push(frame);
    sink.push(claude_result());
    let events = events(&agent).await;
    assert!(accepted(&events, 2));
    assert_eq!(end(&events), (vec![], TurnOutcome::Completed));
    assert!(!agent.take_back(id(2)).await, "it has it");
    assert!(agent.steer(text(3, "too late")).await.is_err());
    assert_eq!(users(&sink).len(), 2);
}

#[tokio::test(start_paused = true)]
async fn claude_goes_on_with_a_message_it_didnt_read() {
    let sink = claude_sink(true);
    let agent = claude(&sink).await;
    agent.send(text(1, "go")).await.unwrap();
    agent.steer(text(2, "also this")).await.unwrap();
    sink.push(claude_result());
    let ended = events(&agent).await;
    assert_eq!(end(&ended), (vec![id(2)], TurnOutcome::Completed));
}

#[tokio::test(start_paused = true)]
async fn claude_gives_an_unread_message_back() {
    let sink = claude_sink(true);
    let agent = claude(&sink).await;
    agent.send(text(1, "go")).await.unwrap();
    agent.steer(text(2, "also this")).await.unwrap();
    assert!(agent.take_back(id(2)).await);
    assert!(!agent.take_back(id(2)).await, "only once");
    assert!(!agent.take_back(id(1)).await, "not the turn's own message");
    sink.push(claude_result());
    assert_eq!(end(&events(&agent).await), (vec![], TurnOutcome::Completed));

    let sink = claude_sink(false);
    let agent = claude(&sink).await;
    agent.send(text(1, "go")).await.unwrap();
    agent.steer(text(2, "also this")).await.unwrap();
    assert!(!agent.take_back(id(2)).await);
}

/// The real CLI runs a message that still waits right after an interrupt.
#[tokio::test(start_paused = true)]
async fn stop_takes_claudes_waiting_messages_back_first() {
    let sink = claude_sink(true);
    let agent = claude(&sink).await;
    agent.send(text(1, "go")).await.unwrap();
    agent.steer(text(2, "also this")).await.unwrap();
    agent.interrupt().await.unwrap();
    let controls = controls(&sink);
    assert_eq!(
        controls[controls.len() - 2..],
        ["cancel_async_message", "interrupt"]
    );
    assert!(
        agent.steer(text(3, "more")).await.is_err(),
        "a stopping turn takes nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn claude_takes_no_command_into_a_turn() {
    let sink = claude_sink(true);
    let agent = claude(&sink).await;
    agent.send(text(1, "go")).await.unwrap();
    assert!(agent.steer(text(2, "/review")).await.is_err());
    assert_eq!(users(&sink).len(), 1);
}

// MARK: Codex

fn codex_sink() -> Arc<Sink> {
    Arc::new(Sink::new(|frame| {
        let (Some(id), Some(method)) = (frame.get("id"), frame["method"].as_str()) else {
            return vec![];
        };
        let result = match method {
            "account/read" => json!({ "account": { "type": "chatgpt" } }),
            "thread/start" => json!({ "thread": { "id": "t1", "cliVersion": "0" }, "model": "m" }),
            "skills/list" => json!({ "data": [] }),
            "turn/start" => json!({ "turn": { "id": "turn1" } }),
            "turn/steer" => json!({ "turnId": "turn1" }),
            _ => json!({}),
        };
        vec![json!({ "id": id, "result": result })]
    }))
}

#[tokio::test(start_paused = true)]
async fn codex_takes_the_message_into_its_turn() {
    let sink = codex_sink();
    let mut spec = LaunchSpec::new(CWD, Profile::default_home("default"));
    spec.policy = PermissionPolicy::Auto;
    let agent = CodexAdapter::new(sink.clone(), spec);
    agent.start(SessionStart::New).await.unwrap();
    assert!(agent.steer(text(9, "too early")).await.is_err());
    agent.send(text(1, "go")).await.unwrap();
    agent.steer(text(2, "also this")).await.unwrap();
    let steers: Vec<Value> = sink
        .sent()
        .into_iter()
        .filter(|f| f["method"] == "turn/steer")
        .collect();
    assert_eq!(steers.len(), 1);
    assert_eq!(steers[0]["params"]["expectedTurnId"], "turn1");
    let client = steers[0]["params"]["clientUserMessageId"].clone();
    assert!(!accepted(&events(&agent).await, 2));
    assert!(!agent.take_back(id(2)).await);

    sink.push(json!({ "method": "item/completed", "params": {
        "threadId": "t1", "turnId": "turn1",
        "item": { "id": "echo", "type": "userMessage", "clientId": client, "content": [] }
    }}));
    agent.steer(text(3, "unread")).await.unwrap();
    sink.push(json!({ "method": "turn/completed", "params": {
        "threadId": "t1", "turn": { "id": "turn1", "status": "completed" }
    }}));
    let events = events(&agent).await;
    let read = events.iter().any(|event| {
        matches!(event, AgentEvent::InputAccepted { input } if *input == id(2))
            || matches!(event, AgentEvent::Message { input: Some(input), .. } if *input == id(2))
    });
    assert!(read, "{events:?}");
    // Codex drops what it didn't read with its turn.
    assert_eq!(end(&events), (vec![], TurnOutcome::Completed));
    assert!(agent.steer(text(4, "too late")).await.is_err());
}

// MARK: Pi

fn pi_report() -> Value {
    let text = json!({ "gate": 1, "cwd": CWD, "tools": ["read", "bash", "edit", "write"] });
    json!({ "type": "extension_ui_request", "id": "gate-0", "method": "setStatus",
        "statusKey": "aitvaras-gate", "statusText": text.to_string() })
}

/// A Pi that runs "go" and queues a message with "also" in it.
fn pi_sink() -> Arc<Sink> {
    Arc::new(Sink::new(|frame| {
        let data = match frame["type"].as_str() {
            Some("get_state") => json!({ "sessionId": "abc-1",
                "model": { "provider": "aitvaras", "id": "scripted:1b" } }),
            Some("get_fork_messages") => json!({ "messages": [] }),
            Some("get_commands") => json!({ "commands": [] }),
            Some("prompt")
                if !frame["streamingBehavior"].is_null()
                    && frame["message"]
                        .as_str()
                        .is_some_and(|m| m.contains("also")) =>
            {
                json!({ "disposition": "queued" })
            }
            Some("prompt") => json!({ "disposition": "started" }),
            _ => json!({}),
        };
        let mut answers = vec![json!({ "type": "response", "id": frame["id"],
            "command": frame["type"], "success": true, "data": data })];
        match frame["type"].as_str() {
            Some("get_state") => answers.push(pi_report()),
            Some("prompt") if frame["message"] == "go" => {
                answers.push(json!({ "type": "agent_start" }));
                answers.push(json!({ "type": "message_start",
                    "message": { "role": "user", "content": "go" } }));
            }
            _ => {}
        }
        answers
    }))
}

async fn pi(sink: &Arc<Sink>, policy: PermissionPolicy) -> PiAdapter {
    let mut spec = LaunchSpec::new(CWD, Profile::default_home("default"));
    spec.policy = policy;
    spec.model_access = Some(pi_access());
    let agent = PiAdapter::new(sink.clone(), spec);
    agent.start(SessionStart::New).await.unwrap();
    agent
}

#[tokio::test(start_paused = true)]
async fn pi_takes_the_message_into_its_turn() {
    let sink = pi_sink();
    let agent = pi(&sink, PermissionPolicy::Auto).await;
    assert!(agent.steer(text(9, "too early")).await.is_err());
    agent.send(text(1, "go")).await.unwrap();
    assert!(accepted(&events(&agent).await, 1));
    agent.steer(text(2, "also this")).await.unwrap();
    assert!(!accepted(&events(&agent).await, 2));
    let prompt = sink.sent().pop().unwrap();
    assert_eq!(prompt["streamingBehavior"], "steer");

    sink.push(json!({ "type": "message_start",
        "message": { "role": "user", "content": "also this" } }));
    sink.push(json!({ "type": "agent_settled" }));
    let events = events(&agent).await;
    assert!(accepted(&events, 2), "{events:?}");
    assert_eq!(end(&events), (vec![], TurnOutcome::Completed));
    assert!(agent.steer(text(3, "too late")).await.is_err());
}

/// A message is no answer to an open plan: the card stays, and the message
/// waits for the next turn.
#[tokio::test(start_paused = true)]
async fn pi_takes_no_message_at_an_open_plan() {
    let sink = pi_sink();
    let agent = pi(&sink, PermissionPolicy::Plan).await;
    agent.send(text(1, "go")).await.unwrap();
    sink.push(
        json!({ "type": "message_end", "message": { "role": "assistant",
        "stopReason": "stop", "content": [{ "type": "text", "text": "The plan." }] } }),
    );
    sink.push(json!({ "type": "agent_settled" }));
    let before = events(&agent).await;
    let plan = |event: &AgentEvent| matches!(event, AgentEvent::Request { .. });
    assert!(before.iter().any(plan), "{before:?}");
    let sent = sink.sent().len();
    assert!(agent.steer(text(2, "also this")).await.is_err());
    assert_eq!(sink.sent().len(), sent, "Pi got nothing");
    assert!(events(&agent).await.is_empty(), "the card is still open");
}

/// Claude Code confirms that it gave the message back, but after the limit:
/// it doesn't go on with it, so nothing may wait for that.
#[tokio::test(start_paused = true)]
async fn claude_gives_a_message_back_late() {
    let first = AtomicBool::new(true);
    let sink = Arc::new(Sink::new(move |frame| match frame["type"].as_str() {
        Some("control_request") if frame["request"]["subtype"] == "cancel_async_message" => {
            vec![]
        }
        Some("control_request") => vec![json!({ "type": "control_response", "response": {
            "subtype": "success", "request_id": frame["request_id"],
            "response": { "commands": [] }
        }})],
        Some("user") if first.swap(false, Ordering::SeqCst) => vec![frame.clone()],
        _ => vec![],
    }));
    let agent = claude(&sink).await;
    agent.send(text(1, "go")).await.unwrap();
    agent.steer(text(2, "also this")).await.unwrap();
    assert!(!agent.take_back(id(2)).await, "no answer in time");
    let cancel = sink.sent().pop().unwrap();
    sink.push(json!({ "type": "control_response", "response": {
        "subtype": "success", "request_id": cancel["request_id"],
        "response": { "cancelled": true }
    }}));
    sink.push(claude_result());
    let events = events(&agent).await;
    assert_eq!(end(&events), (vec![], TurnOutcome::Completed));
}

/// The same, but the turn ended first, and the next one was opened for the
/// message: it ends, or a turn the CLI starts later would count as this one.
#[tokio::test(start_paused = true)]
async fn claude_gives_a_message_back_after_the_turn() {
    let first = AtomicBool::new(true);
    let sink = Arc::new(Sink::new(move |frame| match frame["type"].as_str() {
        Some("control_request") if frame["request"]["subtype"] == "cancel_async_message" => {
            vec![]
        }
        Some("control_request") => vec![json!({ "type": "control_response", "response": {
            "subtype": "success", "request_id": frame["request_id"],
            "response": { "commands": [] }
        }})],
        Some("user") if first.swap(false, Ordering::SeqCst) => vec![frame.clone()],
        _ => vec![],
    }));
    let agent = claude(&sink).await;
    agent.send(text(1, "go")).await.unwrap();
    agent.steer(text(2, "also this")).await.unwrap();
    assert!(!agent.take_back(id(2)).await, "no answer in time");
    let cancel = sink.sent().pop().unwrap();
    sink.push(claude_result());
    let opened = |event: &AgentEvent| {
        matches!(
            event,
            AgentEvent::TurnStarted {
                origin: TurnOrigin::User
            }
        )
    };
    let before = events(&agent).await;
    assert!(before.last().is_some_and(opened), "{before:?}");
    sink.push(json!({ "type": "control_response", "response": {
        "subtype": "success", "request_id": cancel["request_id"],
        "response": { "cancelled": true }
    }}));
    let after = events(&agent).await;
    assert_eq!(
        after,
        [AgentEvent::TurnUnread {
            inputs: vec![id(2)]
        }]
    );
    // A turn of the CLI's own is one again.
    sink.push(json!({ "type": "assistant", "message": {
        "id": "m9", "model": "m", "content": [{ "type": "text", "text": "Done." }]
    }}));
    let own = events(&agent).await;
    assert!(
        own.iter().any(|event| matches!(
            event,
            AgentEvent::TurnStarted {
                origin: TurnOrigin::Autonomous(_)
            }
        )),
        "{own:?}"
    );
}

/// Claude Code is asked to call back after its tools only where the agent has
/// Aitvaras's step list.
#[tokio::test(start_paused = true)]
async fn claude_hears_of_the_step_reminder_at_the_start() {
    for offered in [true, false] {
        let sink = Arc::new(Sink::new(|frame| {
            vec![json!({ "type": "control_response", "response": {
                "subtype": "success", "request_id": frame["request_id"],
                "response": { "commands": [] }
            }})]
        }));
        let agent = ClaudeAdapter::new(sink.clone(), CWD, None).with_steps(offered);
        agent.start(SessionStart::New).await.unwrap();
        let hooks = &sink.sent()[0]["request"]["hooks"]["PostToolUse"];
        assert_eq!(hooks.is_array(), offered, "{hooks}");
    }
}

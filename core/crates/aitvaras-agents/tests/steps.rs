//! The step list: Claude's TodoWrite becomes `PlanUpdated`. (No current
//! Claude CLI offers TodoWrite in `-p` mode, so this is a scripted frame;
//! Codex's `turn/plan/updated` is covered by its plan fixture.)

use std::sync::Arc;

use aitvaras_agents::claude::ClaudeAdapter;
use aitvaras_agents::{Agent, AgentEvent, PlanStep, SessionStart, StepStatus, TurnInput};
use aitvaras_testkit::Sink;
use aitvaras_testkit::scenario::{PROJECT, input_id};
use serde_json::json;

#[tokio::test(start_paused = true)]
async fn claude_todo_list_is_the_step_list() {
    let sink = Arc::new(Sink::new(|frame| match frame["type"].as_str() {
        Some("control_request") => vec![json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": frame["request_id"], "response": { "commands": [] } }
        })],
        Some("user") => vec![
            json!({ "type": "user", "isReplay": true, "message": frame["message"], "uuid": frame["uuid"], "session_id": "s" }),
            json!({ "type": "assistant", "session_id": "s", "uuid": "u1", "parent_tool_use_id": null, "message": {
                "id": "m1", "model": "m", "role": "assistant", "content": [{ "type": "tool_use", "id": "t1", "name": "TodoWrite", "input": { "todos": [
                    { "content": "Read the file", "status": "completed", "activeForm": "Reading" },
                    { "content": "Fix the bug", "status": "in_progress", "activeForm": "Fixing" },
                    { "content": "Run the tests", "status": "pending", "activeForm": "Testing" },
                    { "content": "Malformed" }
                ] } }]
            } }),
            json!({ "type": "result", "is_error": false, "session_id": "s", "uuid": "r1" }),
        ],
        _ => vec![],
    }));
    let agent = ClaudeAdapter::new(sink, PROJECT, None);
    agent.start(SessionStart::New).await.unwrap();
    agent
        .send(TurnInput::text(input_id(1), "fix it"))
        .await
        .unwrap();
    let mut steps = None;
    while let Some(event) = agent.next_event().await {
        match event {
            AgentEvent::PlanUpdated { steps: s } => steps = Some(s),
            AgentEvent::TurnEnded { .. } => break,
            _ => {}
        }
    }
    // A malformed entry drops the whole update rather than showing half a list.
    assert_eq!(steps, None);
    agent.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn claude_todo_list_well_formed() {
    let sink = Arc::new(Sink::new(|frame| match frame["type"].as_str() {
        Some("control_request") => vec![json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": frame["request_id"], "response": { "commands": [] } }
        })],
        Some("user") => vec![
            json!({ "type": "user", "isReplay": true, "message": frame["message"], "uuid": frame["uuid"], "session_id": "s" }),
            json!({ "type": "assistant", "session_id": "s", "uuid": "u1", "parent_tool_use_id": null, "message": {
                "id": "m1", "model": "m", "role": "assistant", "content": [{ "type": "tool_use", "id": "t1", "name": "TodoWrite", "input": { "todos": [
                    { "content": "Read the file", "status": "completed" },
                    { "content": "Fix the bug", "status": "in_progress" },
                    { "content": "Run the tests", "status": "pending" }
                ] } }]
            } }),
            json!({ "type": "result", "is_error": false, "session_id": "s", "uuid": "r1" }),
        ],
        _ => vec![],
    }));
    let agent = ClaudeAdapter::new(sink, PROJECT, None);
    agent.start(SessionStart::New).await.unwrap();
    agent
        .send(TurnInput::text(input_id(1), "fix it"))
        .await
        .unwrap();
    let mut steps = None;
    while let Some(event) = agent.next_event().await {
        match event {
            AgentEvent::PlanUpdated { steps: s } => steps = Some(s),
            AgentEvent::TurnEnded { .. } => break,
            _ => {}
        }
    }
    let step = |text: &str, status| PlanStep {
        text: text.into(),
        status,
    };
    assert_eq!(
        steps,
        Some(vec![
            step("Read the file", StepStatus::Completed),
            step("Fix the bug", StepStatus::InProgress),
            step("Run the tests", StepStatus::Pending),
        ])
    );
    agent.shutdown().await;
}

/// A subagent's calls have no row, but a failed one is reported: the gateway
/// may still work on it.
#[tokio::test(start_paused = true)]
async fn claude_reports_calls_it_gave_up_without_a_row() {
    let sink = Arc::new(Sink::new(|frame| match frame["type"].as_str() {
        Some("control_request") => vec![json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": frame["request_id"], "response": { "commands": [] } }
        })],
        Some("user") => {
            let result = |id: &str, error: bool| {
                json!({ "type": "user", "session_id": "s", "uuid": format!("u-{id}"), "parent_tool_use_id": "t0",
                    "message": { "role": "user", "content": [
                        { "type": "tool_result", "tool_use_id": id, "is_error": error, "content": "x" }
                    ] } })
            };
            // What was moved to the background: its step is over already.
            let task = |id: &str, status: &str| {
                json!({ "type": "system", "subtype": "task_notification", "session_id": "s",
                    "uuid": format!("t-{id}"), "task_id": id, "tool_use_id": id, "status": status })
            };
            vec![
                json!({ "type": "user", "isReplay": true, "message": frame["message"], "uuid": frame["uuid"], "session_id": "s" }),
                result("worked", false),
                result("failed", true),
                task("done", "completed"),
                task("ended", "stopped"),
                json!({ "type": "result", "is_error": false, "session_id": "s", "uuid": "r1" }),
            ]
        }
        _ => vec![],
    }));
    let agent = ClaudeAdapter::new(sink, PROJECT, None);
    agent.start(SessionStart::New).await.unwrap();
    agent
        .send(TurnInput::text(input_id(1), "go"))
        .await
        .unwrap();
    let mut failed = Vec::new();
    while let Some(event) = agent.next_event().await {
        match event {
            AgentEvent::CallGivenUp { call } => failed.push(call),
            AgentEvent::ToolFinished { call, .. } => panic!("{call} has no row"),
            AgentEvent::TurnEnded { .. } => break,
            _ => {}
        }
    }
    assert_eq!(failed, ["failed", "ended"]);
    agent.shutdown().await;
}

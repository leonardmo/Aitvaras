//! The step list: a call of Aitvaras's own tool becomes `PlanUpdated`, and so
//! does Claude's TodoWrite. (No current Claude CLI offers TodoWrite in `-p`
//! mode, which is why Aitvaras has a tool. These are scripted frames; Pi's
//! are in `pi.rs`, and Codex's `turn/plan/updated` is in its plan fixture.)

// Helpers unwrap like the tests do.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use aitvaras_agents::claude::ClaudeAdapter;
use aitvaras_agents::{
    Agent, AgentEvent, PermissionPolicy, PlanStep, SessionStart, StepStatus, TurnInput,
};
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

/// The steps a Claude turn with these calls reports, in order.
async fn reported(
    policy: PermissionPolicy,
    calls: Vec<(Option<&'static str>, serde_json::Value)>,
) -> Vec<Vec<PlanStep>> {
    let sink = Arc::new(Sink::new(move |frame| match frame["type"].as_str() {
        Some("control_request") => vec![json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": frame["request_id"], "response": { "commands": [] } }
        })],
        Some("user") => {
            let mut frames = vec![
                json!({ "type": "user", "isReplay": true, "message": frame["message"], "uuid": frame["uuid"], "session_id": "s" }),
            ];
            for (n, (parent, input)) in calls.iter().enumerate() {
                frames.push(json!({ "type": "assistant", "session_id": "s", "uuid": format!("u{n}"), "parent_tool_use_id": parent, "message": {
                    "id": format!("m{n}"), "model": "m", "role": "assistant", "content": [
                        { "type": "tool_use", "id": format!("t{n}"), "name": "mcp__aitvaras__aitvaras_set_steps", "input": input }
                    ] } }));
            }
            frames.push(
                json!({ "type": "result", "is_error": false, "session_id": "s", "uuid": "r1" }),
            );
            frames
        }
        _ => vec![],
    }));
    let agent = ClaudeAdapter::new(sink, PROJECT, None).with_policy(policy);
    agent.start(SessionStart::New).await.unwrap();
    agent
        .send(TurnInput::text(input_id(1), "fix it"))
        .await
        .unwrap();
    let mut lists = Vec::new();
    while let Some(event) = agent.next_event().await {
        match event {
            AgentEvent::PlanUpdated { steps } => lists.push(steps),
            AgentEvent::TurnEnded { .. } => break,
            _ => {}
        }
    }
    agent.shutdown().await;
    lists
}

#[tokio::test(start_paused = true)]
async fn claudes_calls_of_aitvarass_list_are_the_step_list() {
    let list = |status: &str| json!({ "steps": [{ "text": "Fix the bug", "status": status }] });
    let step = |status| {
        vec![PlanStep {
            text: "Fix the bug".into(),
            status,
        }]
    };
    let calls = vec![
        (None, list("in_progress")),
        // Garbage changes nothing, and neither does a subagent's own list.
        (None, json!({ "steps": [{ "text": "Half a list" }] })),
        (
            Some("t0"),
            json!({ "steps": [{ "text": "A subagent's", "status": "done" }] }),
        ),
        (None, list("done")),
    ];
    assert_eq!(
        reported(PermissionPolicy::Ask, calls.clone()).await,
        [step(StepStatus::InProgress), step(StepStatus::Completed)]
    );
    // The Aitvaras chat has no such tool.
    assert!(reported(PermissionPolicy::Lockdown, calls).await.is_empty());
}

/// The last list or a memory to save may come with the answer, and nothing
/// after it (#683).
#[tokio::test(start_paused = true)]
async fn an_answer_before_the_last_list_is_the_answer() {
    for (text, tool, without) in [
        ("All fixed.", "mcp__aitvaras__aitvaras_set_steps", false),
        ("All fixed.", "mcp__aitvaras__aitvaras_memory_save", false),
        ("All fixed.", "mcp__aitvaras__aitvaras_memory_trash", false),
        // Any other call may be what the text only announced.
        ("I look it up.", "mcp__aitvaras__aitvaras_memory_find", true),
        ("I save it.", "mcp__other__aitvaras_memory_save", true),
        // A list alone is no answer.
        ("", "mcp__aitvaras__aitvaras_set_steps", true),
        ("", "mcp__aitvaras__aitvaras_memory_save", true),
    ] {
        let sink = Arc::new(Sink::new(move |frame| match frame["type"].as_str() {
            Some("control_request") => vec![json!({
                "type": "control_response",
                "response": { "subtype": "success", "request_id": frame["request_id"], "response": { "commands": [] } }
            })],
            Some("user") => {
                let says = |uuid: &str, block: serde_json::Value| {
                    json!({ "type": "assistant", "session_id": "s", "uuid": uuid, "parent_tool_use_id": null, "message": {
                        "id": "m1", "model": "m", "role": "assistant", "content": [block] } })
                };
                vec![
                    json!({ "type": "user", "isReplay": true, "message": frame["message"], "uuid": frame["uuid"], "session_id": "s" }),
                    says("u1", json!({ "type": "text", "text": text })),
                    says(
                        "u2",
                        json!({ "type": "tool_use", "id": "t1", "name": tool, "input": { "steps": [{ "text": "Fix", "status": "done" }] } }),
                    ),
                    json!({ "type": "user", "session_id": "s", "uuid": "u3", "parent_tool_use_id": null,
                        "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": "Shown." }] } }),
                    json!({ "type": "result", "is_error": false, "session_id": "s", "uuid": "r1" }),
                ]
            }
            _ => vec![],
        }));
        let agent = ClaudeAdapter::new(sink, PROJECT, None);
        agent.start(SessionStart::New).await.unwrap();
        agent
            .send(TurnInput::text(input_id(1), "fix it"))
            .await
            .unwrap();
        loop {
            if let AgentEvent::TurnEnded { without_answer, .. } = agent.next_event().await.unwrap()
            {
                assert_eq!(without_answer, without, "{tool} {text:?}");
                break;
            }
        }
        agent.shutdown().await;
    }
}

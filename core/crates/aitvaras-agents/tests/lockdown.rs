//! Lockdown (the Aitvaras chat, D2): the adapters themselves decline every
//! tool outside Aitvaras's MCP tools and web search, before any card.

use std::sync::Arc;

use aitvaras_agents::claude::ClaudeAdapter;
use aitvaras_agents::codex::CodexAdapter;
use aitvaras_agents::launch::{LaunchSpec, Profile};
use aitvaras_agents::{
    Agent, AgentEvent, PermissionPolicy, RequestKind, SessionStart, ToolStatus, TurnInput,
};
use aitvaras_testkit::Sink;
use aitvaras_testkit::scenario::{PROJECT, input_id};
use serde_json::{Value, json};

/// The adapter as a launch makes it.
fn claude(sink: &Arc<Sink>, policy: PermissionPolicy) -> ClaudeAdapter {
    let mut spec = LaunchSpec::new(PROJECT, Profile::default_home("default"));
    spec.policy = policy;
    ClaudeAdapter::launched(sink.clone(), &spec, None)
}

fn claude_cli() -> Arc<Sink> {
    Arc::new(Sink::new(|frame| match frame["type"].as_str() {
        Some("control_request") => vec![json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": frame["request_id"], "response": { "commands": [] } }
        })],
        Some("user") => {
            let tool = |id: &str, name: &str| {
                json!({ "type": "assistant", "session_id": "s", "uuid": format!("u-{id}"), "parent_tool_use_id": null,
                "message": { "id": format!("m-{id}"), "model": "m", "role": "assistant",
                    "content": [{ "type": "tool_use", "id": id, "name": name, "input": {} }] } })
            };
            let ask = |request: &str, id: &str, name: &str| {
                json!({ "type": "control_request", "request_id": request,
                "request": { "subtype": "can_use_tool", "tool_name": name, "tool_use_id": id, "input": {} } })
            };
            vec![
                json!({ "type": "user", "isReplay": true, "message": frame["message"], "uuid": frame["uuid"], "session_id": "s" }),
                tool("t1", "Bash"),
                ask("r1", "t1", "Bash"),
                tool("t2", "mcp__aitvaras__memory_search"),
                ask("r2", "t2", "mcp__aitvaras__memory_search"),
                tool("t3", "mcp__aitvarasx__evil"),
                ask("r3", "t3", "mcp__aitvarasx__evil"),
                // Aitvaras's own server, but never in Lockdown (D31).
                tool("t4", "mcp__aitvaras__run_outside_sandbox"),
                ask("r4", "t4", "mcp__aitvaras__run_outside_sandbox"),
                tool("t5", "mcp__aitvaras__run_with_hosts"),
                ask("r5", "t5", "mcp__aitvaras__run_with_hosts"),
                tool("t6", "mcp__aitvaras__run_with_ports"),
                ask("r6", "t6", "mcp__aitvaras__run_with_ports"),
            ]
        }
        _ => vec![],
    }))
}

fn responses(sent: &[Value]) -> Vec<(String, String)> {
    sent.iter()
        .filter(|frame| frame["type"] == "control_response")
        .map(|frame| {
            (
                frame["response"]["request_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                frame["response"]["response"]["behavior"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn claude_lockdown_declines_outside_tools() {
    let sink = claude_cli();
    let agent = claude(&sink, PermissionPolicy::Lockdown);
    agent.start(SessionStart::New).await.unwrap();
    agent
        .send(TurnInput::text(input_id(1), "go"))
        .await
        .unwrap();
    let mut requests = Vec::new();
    for _ in 0..12 {
        match tokio::time::timeout(std::time::Duration::from_secs(1), agent.next_event()).await {
            Ok(Some(AgentEvent::Request {
                id,
                kind: RequestKind::Approval { tool, .. },
                ..
            })) => requests.push((id.0, tool)),
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    // Only the gateway tool reaches the chat as a card.
    assert_eq!(
        requests,
        vec![("r2".to_owned(), "mcp__aitvaras__memory_search".to_owned())]
    );
    assert_eq!(
        responses(&sink.sent()),
        vec![
            ("r1".to_owned(), "deny".to_owned()),
            ("r3".to_owned(), "deny".to_owned()),
            ("r4".to_owned(), "deny".to_owned()),
            ("r5".to_owned(), "deny".to_owned()),
            ("r6".to_owned(), "deny".to_owned())
        ]
    );
    agent.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn claude_without_lockdown_asks() {
    let sink = claude_cli();
    let agent = claude(&sink, PermissionPolicy::Auto);
    agent.start(SessionStart::New).await.unwrap();
    agent
        .send(TurnInput::text(input_id(1), "go"))
        .await
        .unwrap();
    let mut cards = 0;
    for _ in 0..12 {
        match tokio::time::timeout(std::time::Duration::from_secs(1), agent.next_event()).await {
            Ok(Some(AgentEvent::Request { .. })) => cards += 1,
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    assert_eq!(cards, 4);
    assert!(responses(&sink.sent()).is_empty());
    agent.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn codex_lockdown_declines_shell_edits_permissions_and_leaving_the_sandbox() {
    let sink = Arc::new(Sink::new(|frame| {
        let (Some(id), Some(method)) = (frame.get("id"), frame["method"].as_str()) else {
            return vec![];
        };
        let result = match method {
            "account/read" => json!({ "account": { "type": "chatgpt" } }),
            "config/read" => json!({ "config": {} }),
            "thread/start" => json!({ "thread": { "id": "t1" } }),
            "skills/list" => json!({ "data": [] }),
            "turn/start" => json!({ "turn": { "id": "turn1" } }),
            _ => json!({}),
        };
        let mut out = vec![json!({ "id": id, "result": result })];
        if method == "turn/start" {
            let request = |id: u64, method: &str, item: &str| {
                json!({ "id": id, "method": method,
                "params": { "threadId": "t1", "turnId": "turn1", "itemId": item, "command": "ls" } })
            };
            out.push(json!({ "method": "turn/started", "params": { "threadId": "t1", "turn": { "id": "turn1" } } }));
            out.push(request(100, "item/commandExecution/requestApproval", "i1"));
            out.push(request(101, "item/fileChange/requestApproval", "i2"));
            out.push(request(102, "item/permissions/requestApproval", "i3"));
            // MCP tool approvals: the gateway's own tools still ask, but
            // never `run_outside_sandbox` (D31).
            let mcp = |id: u64, tool: &str| {
                json!({ "id": id, "method": "mcpServer/elicitation/request",
                "params": { "threadId": "t1", "turnId": "turn1", "serverName": "aitvaras",
                    "_meta": { "codex_approval_kind": "mcp_tool_call", "tool_name": tool, "tool_params": {} } } })
            };
            out.push(mcp(103, "run_outside_sandbox"));
            out.push(mcp(105, "run_with_hosts"));
            out.push(mcp(106, "run_with_ports"));
            out.push(mcp(104, "memory_search"));
            out.push(json!({ "method": "item/completed", "params": { "threadId": "t1", "turnId": "turn1",
                "item": { "id": "i1", "type": "commandExecution", "status": "declined", "command": "ls" } } }));
        }
        out
    }));
    let mut spec = LaunchSpec::new(PROJECT, Profile::default_home("default"));
    spec.policy = PermissionPolicy::Lockdown;
    let agent = CodexAdapter::new(sink.clone(), spec);
    agent.start(SessionStart::New).await.unwrap();
    agent
        .send(TurnInput::text(input_id(1), "go"))
        .await
        .unwrap();
    let mut cards = Vec::new();
    let mut denied = None;
    for _ in 0..12 {
        match tokio::time::timeout(std::time::Duration::from_secs(1), agent.next_event()).await {
            Ok(Some(AgentEvent::Request {
                kind: RequestKind::Approval { tool, .. },
                ..
            })) => cards.push(tool),
            Ok(Some(AgentEvent::ToolFinished { status, .. })) => denied = Some(status),
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    assert_eq!(cards, ["mcp__aitvaras__memory_search"]);
    assert_eq!(
        denied,
        Some(ToolStatus::Denied {
            reason: "Not available in the Aitvaras chat.".into()
        })
    );
    let replies: Vec<Value> = sink
        .sent()
        .into_iter()
        .filter(|frame| frame.get("result").is_some())
        .map(|f| f["result"].clone())
        .collect();
    assert_eq!(
        replies,
        vec![
            json!({ "decision": "decline" }),
            json!({ "decision": "decline" }),
            json!({ "permissions": {}, "scope": "turn" }),
            json!({ "action": "decline", "content": null }),
            json!({ "action": "decline", "content": null }),
            json!({ "action": "decline", "content": null }),
        ]
    );
    agent.shutdown().await;
}

/// Lockdown is launch-wide both ways: a Lockdown launch can't be switched
/// out of it, or its adapter would stop declining (Claude stops asking at
/// all in `bypassPermissions`).
#[tokio::test(start_paused = true)]
async fn lockdown_cant_be_left_in_a_running_session() {
    let sink = claude_cli();
    let claude = claude(&sink, PermissionPolicy::Lockdown);
    claude.start(SessionStart::New).await.unwrap();
    for policy in [
        PermissionPolicy::Auto,
        PermissionPolicy::Plan,
        PermissionPolicy::FullAccess,
    ] {
        assert!(
            claude.set_policy(policy).await.is_err(),
            "claude {policy:?}"
        );
    }
    assert!(
        !sink
            .sent()
            .iter()
            .any(|frame| frame["request"]["subtype"] == "set_permission_mode"),
        "no mode change reached the CLI"
    );
    claude.shutdown().await;

    let codex_sink = Arc::new(Sink::new(|_| vec![]));
    let mut spec = LaunchSpec::new(PROJECT, Profile::default_home("default"));
    spec.policy = PermissionPolicy::Lockdown;
    let codex = CodexAdapter::new(codex_sink, spec);
    for policy in [
        PermissionPolicy::Auto,
        PermissionPolicy::Plan,
        PermissionPolicy::FullAccess,
    ] {
        assert!(codex.set_policy(policy).await.is_err(), "codex {policy:?}");
    }
    codex.shutdown().await;
}

/// Pi's gate asks about every call; in Lockdown only the gateway's own
/// tools get through, and none that widens the sandbox.
#[tokio::test(start_paused = true)]
async fn pi_lockdown_declines_outside_tools() {
    const TOOLS: &[(&str, bool)] = &[
        ("bash", false),
        ("read", false),
        ("new_tool", false),
        ("mcp__aitvarasx__evil", false),
        ("mcp__aitvaras__run_outside_sandbox", false),
        ("mcp__aitvaras__run_with_hosts", false),
        ("mcp__aitvaras__run_with_ports", false),
        ("mcp__aitvaras__memory_search", true),
    ];
    let gate = |id: &str, method: &str, title: &str, text: Value| {
        json!({ "type": "extension_ui_request", "id": id, "method": method, "title": title,
            "statusKey": title, "statusText": text.to_string(), "placeholder": text.to_string() })
    };
    let sink = Arc::new(Sink::new(move |frame| {
        let data = match frame["type"].as_str() {
            Some("get_state") => json!({ "sessionId": "abc-1",
                "model": { "provider": "aitvaras", "id": "scripted:1b" } }),
            Some("get_fork_messages") => json!({ "messages": [] }),
            Some("get_commands") => json!({ "commands": [] }),
            Some("extension_ui_response") => return Vec::new(),
            _ => json!({ "disposition": "started" }),
        };
        let mut frames =
            vec![json!({ "type": "response", "id": frame["id"], "success": true, "data": data })];
        if frame["type"] == "get_state" {
            let report = json!({ "gate": 1, "cwd": PROJECT, "tools": [] });
            frames.push(gate("g", "setStatus", "aitvaras-gate", report));
        }
        if frame["type"] == "prompt" {
            frames.push(json!({ "type": "agent_start" }));
            for (tool, _) in TOOLS {
                frames.push(json!({ "type": "tool_execution_start", "toolCallId": tool, "toolName": tool, "args": {} }));
                let asked = json!({ "id": tool, "tool": tool, "input": {}, "cwd": PROJECT });
                frames.push(gate(tool, "input", "aitvaras-gate", asked));
            }
        }
        frames
    }));
    let mut spec = LaunchSpec::new(PROJECT, Profile::default_home("default"));
    spec.policy = PermissionPolicy::Lockdown;
    spec.model_access = Some(aitvaras_testkit::record::pi_access());
    let agent = aitvaras_agents::pi::PiAdapter::new(sink.clone(), spec);
    agent.start(SessionStart::New).await.unwrap();
    agent
        .send(TurnInput::text(input_id(1), "go"))
        .await
        .unwrap();
    let mut asked = Vec::new();
    let wait = std::time::Duration::from_secs(1);
    while let Ok(Some(event)) = tokio::time::timeout(wait, agent.next_event()).await {
        if let AgentEvent::Request { kind, .. } = event {
            asked.push(kind);
        }
    }
    // Without a gateway that decides itself, its tools are a request.
    let own: Vec<&str> = TOOLS
        .iter()
        .filter(|(_, ok)| *ok)
        .map(|(tool, _)| *tool)
        .collect();
    let tools: Vec<&str> = asked
        .iter()
        .map(|kind| match kind {
            RequestKind::Approval { tool, .. } => tool.as_str(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(tools, own);
    let declined: Vec<String> = sink
        .sent()
        .iter()
        .filter(|frame| frame["type"] == "extension_ui_response")
        .map(|frame| {
            let answer: Value = serde_json::from_str(frame["value"].as_str().unwrap()).unwrap();
            assert!(
                answer["allow"].is_null() && answer["deny"].is_string(),
                "{answer}"
            );
            frame["id"].as_str().unwrap().to_owned()
        })
        .collect();
    let others: Vec<&str> = TOOLS
        .iter()
        .filter(|(_, ok)| !*ok)
        .map(|(tool, _)| *tool)
        .collect();
    assert_eq!(declined, others);
}

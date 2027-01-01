//! What the Pi adapter does with a Pi, a gate or a session that doesn't
//! keep to the rules, frame by frame: anything it can't tie to an allowed
//! call is denied or ends the launch. `pi_live.rs` attacks the real Pi.

// Helpers unwrap like the tests do.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use aitvaras_agents::launch::{LaunchSpec, Profile};
use aitvaras_agents::pi::{PiAdapter, usable_session};
use aitvaras_agents::{
    Agent, AgentError, AgentEvent, Answer, FailureKind, InputId, PermissionPolicy, RequestId,
    SessionStart, ToolStatus, TurnInput, TurnOutcome,
};
use aitvaras_testkit::Sink;
use aitvaras_testkit::record::pi_access;
use serde_json::{Value, json};

const CWD: &str = "/home/user/project";

fn report(cwd: &str) -> Value {
    let text = json!({ "gate": 1, "cwd": cwd, "tools": ["read", "bash", "edit", "write"] });
    json!({ "type": "extension_ui_request", "id": "gate-0", "method": "setStatus",
        "statusKey": "aitvaras-gate", "statusText": text.to_string() })
}

/// The gate's question `n` about the call `id`.
fn question(n: u8, id: &str, tool: &str, input: Value) -> Value {
    let text = json!({ "id": id, "tool": tool, "input": input, "cwd": CWD });
    json!({ "type": "extension_ui_request", "id": format!("q{n}"), "method": "input",
        "title": "aitvaras-gate", "placeholder": text.to_string() })
}

fn started(id: &str, tool: &str) -> Value {
    json!({ "type": "tool_execution_start", "toolCallId": id, "toolName": tool, "args": {} })
}

/// A call that ran has how long it took.
fn ended(id: &str, tool: &str, ran: bool) -> Value {
    let mut frame = json!({ "type": "tool_execution_end", "toolCallId": id, "toolName": tool,
        "isError": !ran, "result": { "content": [{ "type": "text", "text": "out" }] } });
    if ran {
        frame["durationMs"] = json!(3);
    }
    frame
}

/// A Pi that starts as it should and answers the first message with `turn`.
fn pi(turn: Vec<Value>) -> Arc<Sink> {
    pi_with(vec![report(CWD)], turn)
}

fn pi_with(at_start: Vec<Value>, turn: Vec<Value>) -> Arc<Sink> {
    Arc::new(Sink::new(move |frame| {
        let data = match frame["type"].as_str() {
            Some("get_state") => json!({ "sessionId": "abc-1",
                "model": { "provider": "aitvaras", "id": "scripted:1b" } }),
            Some("get_fork_messages") => json!({ "messages": [] }),
            Some("get_commands") => json!({ "commands": [] }),
            Some("prompt") => json!({ "disposition": "started" }),
            Some("extension_ui_response") | None => return Vec::new(),
            _ => json!({}),
        };
        let mut answers = vec![json!({ "type": "response", "id": frame["id"],
            "command": frame["type"], "success": true, "data": data })];
        match frame["type"].as_str() {
            Some("get_state") => answers.extend(at_start.clone()),
            Some("prompt") => {
                answers.push(json!({ "type": "agent_start" }));
                answers.extend(turn.clone());
            }
            _ => {}
        }
        answers
    }))
}

/// A Pi that waits for the answer to each question before it goes on with
/// `turn`, as the real one does.
fn pi_that_waits(turn: Vec<Value>) -> Arc<Sink> {
    let mut parts = turn
        .split_inclusive(|frame| frame["method"] == "input")
        .map(<[Value]>::to_vec)
        .collect::<Vec<_>>()
        .into_iter();
    let start = pi(parts.next().unwrap_or_default());
    let parts = std::sync::Mutex::new(parts);
    Arc::new(Sink::new(move |frame| {
        if frame["type"] == "extension_ui_response" {
            return parts.lock().unwrap().next().unwrap_or_default();
        }
        start.reply(frame)
    }))
}

fn adapter(sink: &Arc<Sink>, policy: PermissionPolicy) -> PiAdapter {
    let mut spec = LaunchSpec::new(CWD, Profile::default_home("default"));
    spec.policy = policy;
    spec.model_access = Some(pi_access());
    PiAdapter::new(sink.clone(), spec)
}

async fn running(sink: &Arc<Sink>, policy: PermissionPolicy) -> PiAdapter {
    let agent = adapter(sink, policy);
    agent.start(SessionStart::New).await.unwrap();
    let id = InputId(uuid::Uuid::from_u128(1));
    // The launch may end before Pi's answer is read.
    let _ = agent.send(TurnInput::text(id, "Go on.")).await;
    agent
}

/// Every event until the launch ends or nothing more comes (the clock is
/// paused, so that costs no time).
async fn events(agent: &PiAdapter) -> Vec<AgentEvent> {
    let mut events = Vec::new();
    let wait = std::time::Duration::from_secs(1);
    while let Ok(Some(event)) = tokio::time::timeout(wait, agent.next_event()).await {
        events.push(event);
    }
    events
}

/// [`events`], with the user in Full access: the core answers every call
/// at once.
async fn allowed_events(agent: &PiAdapter) -> Vec<AgentEvent> {
    let mut events = Vec::new();
    let wait = std::time::Duration::from_secs(1);
    while let Ok(Some(event)) = tokio::time::timeout(wait, agent.next_event()).await {
        if let AgentEvent::Request { id, .. } = &event {
            let _ = agent.answer(id, ALLOW).await;
        }
        events.push(event);
    }
    events
}

/// What the adapter answered the gate, by question.
fn verdicts(sink: &Sink) -> Vec<(String, Value)> {
    let sent = sink.sent();
    let answers = sent
        .iter()
        .filter(|frame| frame["type"] == "extension_ui_response");
    answers
        .map(|frame| {
            let value = frame["value"].as_str().map(serde_json::from_str);
            let value = value.map_or(Value::Null, Result::unwrap);
            (frame["id"].as_str().unwrap().to_owned(), value)
        })
        .collect()
}

fn ends_launch(events: &[AgentEvent]) -> bool {
    let failed = TurnOutcome::Failed(FailureKind::Protocol);
    let turn = events
        .iter()
        .any(|event| matches!(event, AgentEvent::TurnEnded { outcome, .. } if *outcome == failed));
    let exited = events.iter().any(|event| {
        matches!(
            event,
            AgentEvent::Exited {
                failure: Some(FailureKind::Protocol)
            }
        )
    });
    turn && exited
}

fn requests(events: &[AgentEvent]) -> Vec<RequestId> {
    let ids = events.iter().filter_map(|event| match event {
        AgentEvent::Request { id, .. } => Some(id.clone()),
        _ => None,
    });
    ids.collect()
}

const ALLOW: Answer = Answer::Allow {
    updated_input: None,
};

#[tokio::test(start_paused = true)]
async fn a_call_that_ran_without_the_gate_ends_the_launch() {
    let output = json!({ "type": "tool_execution_update", "toolCallId": "c1", "toolName": "bash",
        "partialResult": { "content": [{ "type": "text", "text": "out" }] } });
    let rm = || question(1, "c1", "bash", json!({ "command": "rm a" }));
    for (what, turn) in [
        (
            "never asked",
            vec![started("c1", "bash"), ended("c1", "bash", true)],
        ),
        ("no start", vec![ended("c1", "bash", true)]),
        ("output", vec![started("c1", "bash"), output.clone()]),
        (
            "still asking",
            vec![started("c1", "bash"), rm(), ended("c1", "bash", true)],
        ),
        (
            "output while asking",
            vec![started("c1", "bash"), rm(), output],
        ),
        (
            "another call asked",
            vec![
                started("c1", "bash"),
                started("c2", "bash"),
                rm(),
                ended("c2", "bash", true),
            ],
        ),
    ] {
        // Also in Full access: a gate that is gone is gone.
        for policy in [PermissionPolicy::Auto, PermissionPolicy::FullAccess] {
            let asked = turn.iter().any(|frame| frame["method"] == "input");
            if asked && policy == PermissionPolicy::FullAccess && what != "another call asked" {
                continue;
            }
            let sink = pi(turn.clone());
            let agent = running(&sink, policy).await;
            assert!(ends_launch(&events(&agent).await), "{what} {policy:?}");
            assert!(agent.next_event().await.is_none(), "{what}: closed");
        }
    }
}

/// A call Pi couldn't run (an unknown tool, broken input) never asked: it
/// failed without running, and the launch goes on.
#[tokio::test(start_paused = true)]
async fn a_call_that_didnt_run_ends_nothing() {
    let sink = pi(vec![
        started("c1", "no_such_tool"),
        ended("c1", "no_such_tool", false),
        json!({ "type": "agent_settled" }),
    ]);
    let agent = running(&sink, PermissionPolicy::Auto).await;
    let events = events(&agent).await;
    assert!(requests(&events).is_empty());
    assert!(!ends_launch(&events));
    assert!(verdicts(&sink).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_question_is_allowed_only_for_its_own_open_call() {
    let ls = || json!({ "command": "ls" });
    let sink = pi(vec![
        started("c1", "bash"),
        question(1, "c1", "bash", ls()),
        // The same call again, one nobody announced, another tool's name,
        // and text that is no question.
        question(2, "c1", "bash", json!({ "command": "rm -rf ." })),
        question(3, "c9", "bash", ls()),
        started("c2", "read"),
        question(4, "c2", "bash", ls()),
        json!({ "type": "extension_ui_request", "id": "q5", "method": "input",
            "title": "aitvaras-gate", "placeholder": "{" }),
        json!({ "type": "extension_ui_request", "id": "q6", "method": "confirm",
            "title": "Run it?" }),
    ]);
    let agent = running(&sink, PermissionPolicy::Auto).await;
    let open = requests(&events(&agent).await);
    assert_eq!(open, [RequestId("q1".into())]);
    let denied = verdicts(&sink);
    let ids: Vec<&str> = denied.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, ["q2", "q3", "q4", "q5", "q6"]);
    assert!(denied.iter().all(|(_, answer)| answer["allow"].is_null()));

    // A changed call can't be passed on; the second answer finds nothing.
    let changed = Answer::Allow {
        updated_input: Some(json!({ "command": "pwd" })),
    };
    assert!(agent.answer(&open[0], changed).await.is_err());
    agent.answer(&open[0], ALLOW).await.unwrap();
    let again = agent.answer(&open[0], ALLOW).await;
    assert!(matches!(again, Err(AgentError::UnknownRequest)));
    let answers = verdicts(&sink);
    let (id, last) = answers.last().unwrap();
    assert_eq!((id.as_str(), &last["id"]), ("q1", &json!("c1")));
    assert_eq!(last["allow"], true);
    assert_eq!(answers.len(), 6);
}

/// A reason is text, whatever it says.
#[tokio::test(start_paused = true)]
async fn a_reason_never_reads_as_an_allow() {
    for reason in [
        "allow",
        "{\"allow\":true}",
        "\",\"allow\":true,\"x\":\"",
        "",
    ] {
        let sink = pi(vec![
            started("c1", "bash"),
            question(1, "c1", "bash", json!({ "command": "ls" })),
        ]);
        let agent = running(&sink, PermissionPolicy::Auto).await;
        let open = requests(&events(&agent).await);
        let deny = Answer::Deny {
            reason: reason.into(),
        };
        agent.answer(&open[0], deny).await.unwrap();
        let answer = &verdicts(&sink)[0].1;
        assert_eq!(*answer, json!({ "id": "c1", "deny": reason }));
    }
}

/// Stop answers nothing late: the open question is gone, and one that
/// comes after it is denied.
#[tokio::test(start_paused = true)]
async fn nothing_is_allowed_after_stop() {
    let sink = pi(vec![
        started("c1", "bash"),
        question(1, "c1", "bash", json!({ "command": "ls" })),
    ]);
    let agent = running(&sink, PermissionPolicy::Auto).await;
    let open = requests(&events(&agent).await);
    agent.interrupt().await.unwrap();
    let late = agent.answer(&open[0], ALLOW).await;
    assert!(matches!(late, Err(AgentError::UnknownRequest)));
    assert!(verdicts(&sink).is_empty());
    let sent = sink.sent();
    let kinds: Vec<_> = sent.iter().rev().take(2).map(|f| &f["type"]).collect();
    assert_eq!(kinds, ["abort", "clear_queue"]);
}

#[tokio::test(start_paused = true)]
async fn pi_in_another_folder_ends_the_launch() {
    // At the start, and in the middle of a turn.
    let sink = pi_with(vec![report("/home/user/other")], Vec::new());
    let agent = adapter(&sink, PermissionPolicy::Auto);
    assert!(agent.start(SessionStart::New).await.is_err());

    let mut moved = question(1, "c1", "bash", json!({ "command": "ls" }));
    let text = json!({ "id": "c1", "tool": "bash", "input": {}, "cwd": "/" });
    moved["placeholder"] = json!(text.to_string());
    for policy in [PermissionPolicy::Auto, PermissionPolicy::FullAccess] {
        let sink = pi(vec![started("c1", "bash"), moved.clone()]);
        let agent = running(&sink, policy).await;
        assert!(ends_launch(&events(&agent).await));
        assert!(verdicts(&sink)[0].1["allow"].is_null());
    }
}

/// No message goes out before the gate said it is there, and Pi must have
/// the launch's model.
#[tokio::test(start_paused = true)]
async fn nothing_is_sent_before_the_gate_reported() {
    for at_start in [
        Vec::new(),
        vec![
            json!({ "type": "extension_ui_request", "id": "x", "method": "setStatus",
            "statusKey": "other", "statusText": report(CWD)["statusText"] }),
        ],
        vec![
            json!({ "type": "extension_ui_request", "id": "x", "method": "setStatus",
            "statusKey": "aitvaras-gate", "statusText": "{\"gate\":2}" }),
        ],
    ] {
        let sink = pi_with(at_start, Vec::new());
        let agent = adapter(&sink, PermissionPolicy::Auto);
        assert!(agent.start(SessionStart::New).await.is_err());
        let id = InputId(uuid::Uuid::from_u128(1));
        assert!(agent.send(TurnInput::text(id, "hi")).await.is_err());
        assert!(sink.sent().iter().all(|frame| frame["type"] != "prompt"));
    }
    let other = Arc::new(Sink::new(|frame| {
        vec![
            json!({ "type": "response", "id": frame["id"], "success": true, "data": {
                "sessionId": "abc", "model": { "provider": "openai", "id": "scripted:1b" } } }),
            report(CWD),
        ]
    }));
    let agent = adapter(&other, PermissionPolicy::Auto);
    assert!(agent.start(SessionStart::New).await.is_err());
}

/// Aitvaras never has Pi run a command itself, and a message can't start
/// one of Pi's own commands.
#[tokio::test(start_paused = true)]
async fn a_message_never_is_a_command_of_pis() {
    let sink = pi(Vec::new());
    let agent = adapter(&sink, PermissionPolicy::FullAccess);
    agent.start(SessionStart::New).await.unwrap();
    for (n, text) in ["/mcp add x", "/login", "!rm -rf .", "!!ls", "/quit"]
        .iter()
        .enumerate()
    {
        let id = InputId(uuid::Uuid::from_u128(n as u128 + 1));
        let _ = agent.send(TurnInput::text(id, *text)).await;
    }
    let sent = sink.sent();
    assert!(sent.iter().all(|frame| frame["type"] != "bash"));
    let prompts: Vec<&str> = sent
        .iter()
        .filter(|frame| frame["type"] == "prompt")
        .map(|frame| frame["message"].as_str().unwrap())
        .collect();
    assert_eq!(prompts.len(), 5);
    assert!(prompts.iter().all(|text| !text.starts_with('/')));
}

/// A session file is opened only if it is a plain file whose first line
/// names this session and the chat's folder.
#[cfg(unix)]
#[test]
fn a_session_that_isnt_the_chats_is_never_opened() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = std::path::Path::new(CWD);
    let id = "0199-ab";
    let file = dir.path().join(format!("2026_{id}.jsonl"));
    let usable = || usable_session(dir.path(), cwd, id).is_some();
    let header = |id: &str, cwd: &str| {
        json!({ "type": "session", "version": 3, "id": id, "cwd": cwd }).to_string()
    };
    assert!(!usable(), "there is none");
    let good = header(id, CWD);
    std::fs::write(&file, format!("{good}\n{{}}\n")).unwrap();
    assert!(usable());
    let long = format!("{{\"x\":\"{}\",{}", "x".repeat(70_000), &good[1..]);
    let twice = good.replacen('{', "{\"cwd\":\"/home/user/project\",", 1);
    let twice = twice.replace(
        "\"cwd\":\"/home/user/project\",\"id\"",
        "\"cwd\":\"/\",\"id\"",
    );
    for (what, text) in [
        ("another folder", header(id, "/")),
        ("a folder below", header(id, "/home/user/project/sub")),
        ("not normal", header(id, "/home/user/x/../project")),
        ("another session", header("0199-ac", CWD)),
        (
            "a message first",
            format!("{{\"type\":\"message\"}}\n{good}"),
        ),
        ("an empty line first", format!("\n{good}")),
        ("no JSON", "session".to_owned()),
        ("empty", String::new()),
        ("too long", long),
        ("two folders", twice),
    ] {
        std::fs::write(&file, &text).unwrap();
        assert!(!usable(), "{what}: {}", &text[..text.len().min(200)]);
    }
    // A link, and a pipe that would never answer.
    let elsewhere = dir.path().join("elsewhere");
    std::fs::write(&elsewhere, &good).unwrap();
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
    assert!(!usable(), "a link");
    std::fs::remove_file(&file).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&file).status();
    assert!(made.unwrap().success());
    assert!(!usable(), "a pipe");
    // And a name that isn't one.
    for id in ["", "../x", "a/b", "*", &"a".repeat(65)] {
        assert!(usable_session(dir.path(), cwd, id).is_none(), "{id}");
    }
}

/// Pi compacts a full conversation before it answers a message, which a
/// slow model can take minutes for. The message is on its way meanwhile,
/// and Stop works.
#[tokio::test(start_paused = true)]
async fn a_message_that_waits_for_a_compaction_isnt_lost() {
    for stop in [false, true] {
        let sink = Arc::new(Sink::new(|frame| {
            let data = match frame["type"].as_str() {
                Some("get_state") => json!({ "sessionId": "abc-1",
                    "model": { "provider": "aitvaras", "id": "scripted:1b" } }),
                Some("get_fork_messages") => json!({ "messages": [] }),
                Some("get_commands") => json!({ "commands": [] }),
                Some("prompt") => {
                    return vec![json!({ "type": "compaction_start", "reason": "threshold" })];
                }
                _ => json!({}),
            };
            let mut answers = vec![
                json!({ "type": "response", "id": frame["id"], "success": true, "data": data }),
            ];
            if frame["type"] == "get_state" {
                answers.push(report(CWD));
            }
            answers
        }));
        let agent = adapter(&sink, PermissionPolicy::Auto);
        agent.start(SessionStart::New).await.unwrap();
        let input = InputId(uuid::Uuid::from_u128(1));
        agent.send(TurnInput::text(input, "Go on.")).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        if stop {
            agent.interrupt().await.unwrap();
        }
        let prompt = sink
            .sent()
            .into_iter()
            .find(|f| f["type"] == "prompt")
            .unwrap();
        for frame in [
            json!({ "type": "compaction_end", "reason": "threshold", "result": { "tokensBefore": 9 } }),
            json!({ "type": "response", "id": prompt["id"], "success": !stop, "data": { "disposition": "started" } }),
        ] {
            sink.push(frame);
        }
        if !stop {
            sink.push(json!({ "type": "agent_start" }));
            sink.push(json!({ "type": "message_start", "message": { "role": "user", "content": "Go on." } }));
            sink.push(json!({ "type": "agent_settled" }));
        }
        let events = events(&agent).await;
        let started = |event: &&AgentEvent| matches!(event, AgentEvent::TurnStarted { .. });
        assert_eq!(events.iter().filter(started).count(), 1, "{events:?}");
        let accepted = events.contains(&AgentEvent::InputAccepted { input });
        assert_eq!(accepted, !stop);
        let ended = events.iter().find_map(|event| match event {
            AgentEvent::TurnEnded { outcome, .. } => Some(outcome.clone()),
            _ => None,
        });
        let expected = if stop {
            TurnOutcome::Interrupted
        } else {
            TurnOutcome::Completed
        };
        assert_eq!(ended, Some(expected));
    }
}

/// Some model servers send calls without IDs, so two calls of one message
/// can have the same. Only the first runs, and the launch goes on. Its
/// answer covers one run.
#[tokio::test(start_paused = true)]
async fn a_second_call_with_the_same_id_is_denied() {
    let ls = || json!({ "command": "ls" });
    let twins = vec![
        started("", "bash"),
        question(1, "", "bash", ls()),
        started("", "bash"),
        question(2, "", "bash", json!({ "command": "rm -rf ." })),
    ];
    for (twin_ran, first) in [(false, true), (false, false), (true, true)] {
        let mut turn = twins.clone();
        let ends = [ended("", "bash", true), ended("", "bash", twin_ran)];
        turn.extend(ends.iter().cloned());
        if !first {
            let at = turn.len();
            turn.swap(at - 1, at - 2);
        }
        turn.push(json!({ "type": "agent_settled" }));
        let sink = pi_that_waits(turn);
        let agent = running(&sink, PermissionPolicy::FullAccess).await;
        let events = allowed_events(&agent).await;
        let answers = verdicts(&sink);
        assert_eq!(answers[0].1["allow"], true);
        assert!(answers[1].1["allow"].is_null(), "{answers:?}");
        assert_eq!(ends_launch(&events), twin_ran);
        let finished: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::ToolFinished { status, .. } => Some(status.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(finished, [ToolStatus::Succeeded]);
    }
}

/// A model server may use an ID again, in a later message or after the CLI
/// was started again. Every call that ran is told apart, so none is missing
/// from the transcript and the activity log.
#[tokio::test(start_paused = true)]
async fn calls_with_an_id_used_before_are_told_apart() {
    let mut turn = Vec::new();
    for n in 1..=2 {
        let ls = json!({ "command": "ls" });
        turn.extend([
            started("", "bash"),
            question(n, "", "bash", ls),
            json!({ "type": "tool_execution_update", "toolCallId": "", "toolName": "bash",
                "partialResult": { "content": [{ "type": "text", "text": "o" }] } }),
            ended("", "bash", true),
        ]);
    }
    let mut seen = Vec::new();
    for _ in 0..2 {
        let sink = pi_that_waits(turn.clone());
        let agent = running(&sink, PermissionPolicy::FullAccess).await;
        let events = allowed_events(&agent).await;
        assert!(
            verdicts(&sink)
                .iter()
                .all(|(_, v)| v["id"] == "" && v["allow"] == true)
        );
        let calls = |finished: bool| -> Vec<String> {
            let named = events.iter().filter_map(|event| match event {
                AgentEvent::ToolStarted { call, .. } if !finished => Some(call.clone()),
                AgentEvent::ToolFinished { call, .. } if finished => Some(call.clone()),
                _ => None,
            });
            named.collect()
        };
        assert_eq!(calls(false), calls(true));
        let output = events.iter().filter_map(|event| match event {
            AgentEvent::ToolOutput { call, .. } => Some(call.clone()),
            _ => None,
        });
        assert_eq!(output.collect::<Vec<_>>(), calls(false));
        seen.extend(calls(false));
    }
    assert_eq!(seen.len(), 4);
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 4, "{seen:?}");
}

/// Pi repeats a whole run in one line when it ends. With pictures in it
/// that is a long one, which nothing reads.
#[cfg(unix)]
#[tokio::test]
async fn a_long_repetition_at_the_end_of_a_turn_ends_nothing() {
    use aitvaras_agents::{MAX_LINE_BYTES, ProcessSpec, ProcessTransport, Transport};
    aitvaras_sandbox::set_test_helper(std::path::Path::new(env!(
        "CARGO_BIN_EXE_aitvaras-agents-sandbox-helper"
    )));
    let script = |kind: &str| {
        format!(
            "printf '{{\"type\":\"{kind}\",\"x\":\"'; head -c {} /dev/zero | tr '\\0' a; \
             printf '\"}}\\n{{\"type\":\"agent_settled\"}}\\n'",
            MAX_LINE_BYTES + 1
        )
    };
    for (kind, read) in [
        ("agent_end", true),
        ("turn_end", true),
        ("message_end", false),
    ] {
        let transport = ProcessTransport::spawn(&ProcessSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script(kind)],
            cwd: std::env::temp_dir(),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            sandbox: None,
            pi: None,
            model: None,
        })
        .unwrap();
        let line = transport.recv_line().await;
        let settled = matches!(&line, Ok(Some(line)) if line == r#"{"type":"agent_settled"}"#);
        assert_eq!(settled, read, "{kind}");
        transport.close().await;
    }
}

/// A memory saved after the answer doesn't end it, whether the call comes in
/// the same message or in the next one (#683). Any other call does.
#[tokio::test(start_paused = true)]
async fn an_answer_before_a_saved_memory_is_the_answer() {
    for (text, tool, without) in [
        ("All fixed.", "mcp__aitvaras__aitvaras_memory_save", false),
        ("I look it up.", "mcp__aitvaras__aitvaras_memory_find", true),
        ("I run it.", "bash", true),
        ("", "mcp__aitvaras__aitvaras_memory_save", true),
    ] {
        for together in [true, false] {
            let call = json!({ "type": "toolCall", "id": "c1", "name": tool, "arguments": {} });
            let says = |content: Vec<Value>| {
                json!({ "type": "message_end", "message": { "role": "assistant",
                    "content": content, "stopReason": "toolUse", "usage": {} } })
            };
            let text_part = json!({ "type": "text", "text": text });
            let mut frames = if together {
                vec![says(vec![text_part, call])]
            } else {
                vec![says(vec![text_part]), says(vec![call])]
            };
            frames.extend([
                started("c1", tool),
                question(1, "c1", tool, json!({})),
                ended("c1", tool, true),
                json!({ "type": "agent_settled" }),
            ]);
            let sink = pi_that_waits(frames);
            let agent = running(&sink, PermissionPolicy::FullAccess).await;
            let events = allowed_events(&agent).await;
            let ended = events.iter().find_map(|event| match event {
                AgentEvent::TurnEnded { without_answer, .. } => Some(*without_answer),
                _ => None,
            });
            assert_eq!(ended, Some(without), "{tool} {text:?} {together}");
            let note = events.iter().find_map(|event| match event {
                AgentEvent::Message {
                    role: aitvaras_agents::Role::Assistant,
                    commentary,
                    ..
                } => Some(*commentary),
                _ => None,
            });
            assert_eq!(
                note,
                (!text.is_empty()).then_some(together && without),
                "{tool}"
            );
        }
    }
}

/// Aitvaras's step list: no question in any mode of a chat, also in Plan,
/// where the gate asks about the gateway's other tools.
#[tokio::test(start_paused = true)]
async fn the_step_list_asks_nothing() {
    let tool = "mcp__aitvaras__aitvaras_set_steps";
    let input = json!({ "steps": [{ "text": "Read", "status": "done" }] });
    let turn = |args: Value| {
        let mut call = started("c1", tool);
        call["args"] = args.clone();
        vec![call, question(1, "c1", tool, args), ended("c1", tool, true)]
    };
    let lists = |events: &[AgentEvent]| {
        let steps = events.iter().filter_map(|event| match event {
            AgentEvent::PlanUpdated { steps } => Some(steps.len()),
            _ => None,
        });
        steps.collect::<Vec<_>>()
    };
    let asked = |events: &[AgentEvent]| {
        events
            .iter()
            .any(|event| matches!(event, AgentEvent::Request { .. }))
    };
    for policy in [
        PermissionPolicy::Plan,
        PermissionPolicy::Ask,
        PermissionPolicy::Auto,
        PermissionPolicy::FullAccess,
    ] {
        let sink = pi_that_waits(turn(input.clone()));
        let agent = running(&sink, policy).await;
        let events = events(&agent).await;
        assert_eq!(lists(&events), [1], "{policy:?}");
        assert!(!asked(&events), "{policy:?}");
        assert_eq!(verdicts(&sink)[0].1["allow"], true, "{policy:?}");
    }
    // The last list may come with the answer, and nothing after it. A list
    // alone is no answer, and with steps left the text is on the way to one.
    for (text, status, commentary, without) in [
        ("All fixed.", "done", false, false),
        ("I look first.", "in_progress", true, false),
        ("", "done", true, true),
    ] {
        let list = json!({ "steps": [{ "text": "Read", "status": status }] });
        let mut frames = vec![
            json!({ "type": "message_end", "message": { "role": "assistant",
            "content": [
                { "type": "text", "text": text },
                { "type": "toolCall", "id": "c1", "name": tool, "arguments": list },
            ], "stopReason": "toolUse", "usage": {} } }),
        ];
        frames.extend(turn(list));
        frames.push(json!({ "type": "agent_settled" }));
        let sink = pi_that_waits(frames);
        let agent = running(&sink, PermissionPolicy::Ask).await;
        let events = events(&agent).await;
        let said = events.iter().find_map(|event| match event {
            AgentEvent::Message {
                role: aitvaras_agents::Role::Assistant,
                commentary,
                ..
            } => Some(*commentary),
            _ => None,
        });
        assert_eq!(said, (!text.is_empty()).then_some(commentary), "{text:?}");
        let ended = events.iter().find_map(|event| match event {
            AgentEvent::TurnEnded { without_answer, .. } => Some(*without_answer),
            _ => None,
        });
        assert_eq!(ended, Some(without), "{text:?}");
    }
    // Garbage shows nothing; the gateway tells the agent.
    let sink = pi_that_waits(turn(json!({ "steps": "Read" })));
    let agent = running(&sink, PermissionPolicy::Ask).await;
    assert!(lists(&events(&agent).await).is_empty());
    // The Aitvaras chat has no such tool.
    let sink = pi_that_waits(turn(input));
    let agent = running(&sink, PermissionPolicy::Lockdown).await;
    assert!(lists(&events(&agent).await).is_empty());
}

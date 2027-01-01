//! Regression checks from the Swift app's bugs (docs/CARRY-OVER.md):
//! #23, #86, #43, #57, plus the usage-limit stop and other failure paths.

mod common;

use std::path::Path;
use std::sync::Arc;

use aitvaras_agents::AgentKind::{Claude, Codex};
use aitvaras_agents::claude::ClaudeAdapter;
use aitvaras_agents::codex::CodexAdapter;
use aitvaras_agents::launch::{LaunchSpec, Profile};
use aitvaras_agents::transcript::{Row, ToolState};
use aitvaras_agents::{
    Agent, AgentEvent, AgentKind, CatchUp, PermissionPolicy, SessionStart, ToolStatus, TurnInput,
    TurnOutcome,
};
use aitvaras_testkit::Sink;
use aitvaras_testkit::scenario::{self, PROJECT, Reply, Scenario, Step, Wait, input_id};
use common::{codex_spec, replay_scenario, replay_with};
use serde_json::{Value, json};

fn turn_ends(events: &[AgentEvent]) -> Vec<(Vec<aitvaras_agents::InputId>, TurnOutcome, bool)> {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::TurnEnded {
                inputs,
                outcome,
                without_answer,
                ..
            } => Some((inputs.clone(), outcome.clone(), *without_answer)),
            _ => None,
        })
        .collect()
}

fn tool_rows(rows: &[Row]) -> Vec<(&str, &ToolState)> {
    rows.iter()
        .filter_map(|row| match row {
            Row::Tool { name, state, .. } => Some((name.as_str(), state)),
            _ => None,
        })
        .collect()
}

/// #23: a turn with several tool calls, where tool-result frames carry
/// their own UUIDs, keeps its user input and completes.
#[tokio::test(start_paused = true)]
async fn multi_tool_turns_survive() {
    for kind in [Claude, Codex] {
        let run = replay_scenario(kind, "multi-tool").await;
        let tools = tool_rows(run.transcript.rows());
        assert_eq!(tools.len(), 2, "{kind:?}: {tools:?}");
        assert!(
            tools
                .iter()
                .all(|(_, state)| **state == ToolState::Succeeded),
            "{kind:?}"
        );
        assert_eq!(
            turn_ends(&run.events),
            vec![(vec![input_id(1)], TurnOutcome::Completed, false)],
            "{kind:?}"
        );
        // Exactly one user message, bound to the input that was sent.
        let users: Vec<_> = run
            .events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    AgentEvent::Message {
                        role: aitvaras_agents::Role::User,
                        ..
                    }
                )
            })
            .collect();
        assert_eq!(users.len(), 1, "{kind:?}: {users:?}");
        assert!(
            matches!(users[0], AgentEvent::Message { input: Some(id), .. } if *id == input_id(1))
        );
        assert!(matches!(
            run.transcript.rows().first(),
            Some(Row::User { accepted: true, .. })
        ));
    }
}

/// #57: a call that needed approval keeps its row after approval, and a
/// denied call shows as denied with the reason.
#[tokio::test(start_paused = true)]
async fn approved_calls_stay_visible() {
    for kind in [Claude, Codex] {
        let run = replay_scenario(kind, "approval").await;
        let rows = run.transcript.rows();
        let tools = tool_rows(rows);
        assert_eq!(tools.len(), 1, "{kind:?}: {tools:?}");
        assert_eq!(tools[0].1, &ToolState::Succeeded, "{kind:?}");
        assert!(
            rows.iter()
                .any(|row| matches!(row, Row::Card { answered: true, .. })),
            "{kind:?}"
        );
        assert_eq!(turn_ends(&run.events)[0].1, TurnOutcome::Completed);

        let run = replay_scenario(kind, "denied").await;
        let tools = tool_rows(run.transcript.rows());
        assert_eq!(tools.len(), 1, "{kind:?}: {tools:?}");
        assert_eq!(
            tools[0].1,
            &ToolState::Denied {
                reason: "Not now, the user wants to review first.".into()
            },
            "{kind:?}"
        );
        // The turn goes on after a denial and ends with an answer.
        assert_eq!(
            turn_ends(&run.events),
            vec![(vec![input_id(1)], TurnOutcome::Completed, false)]
        );
        assert!(matches!(
            run.transcript.rows().last(),
            Some(Row::Assistant { .. })
        ));
    }
}

/// #43: a local command shows as the command with its output attached,
/// never as raw `<command-name>` markup or a duplicate assistant message.
#[tokio::test(start_paused = true)]
async fn local_commands_render_as_commands() {
    let run = replay_scenario(Claude, "slash-command").await;
    let rows = run.transcript.rows();
    let Some(Row::Command {
        command,
        output,
        input,
    }) = rows.first()
    else {
        panic!("first row should be the command: {rows:?}");
    };
    assert_eq!(command, "/context");
    assert_eq!(*input, Some(input_id(1)));
    assert!(output.contains("Context Usage"));
    let text = serde_json::to_string(rows).unwrap_or_default();
    assert!(!text.contains("<command-name>") && !text.contains("local-command-stdout"));
    let outputs = rows.iter().filter(|row| match row {
        Row::Assistant { text, .. } => text.contains("Context Usage"),
        _ => false,
    });
    assert_eq!(
        outputs.count(),
        0,
        "the command output also appeared as a message"
    );
}

fn claude_sink() -> Arc<Sink> {
    Arc::new(Sink::new(|frame| match frame["type"].as_str() {
        Some("control_request") => vec![json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": frame["request_id"], "response": {
                "commands": [
                    { "name": "compact", "description": "", "builtin": true },
                    { "name": "review", "description": "", "builtin": true },
                    { "name": "shout", "description": "(project)" }
                ]
            }}
        })],
        Some("user") => vec![frame.clone()],
        _ => vec![],
    }))
}

fn sent_texts(sink: &Sink) -> Vec<String> {
    sink.sent()
        .iter()
        .filter(|frame| frame["type"] == "user")
        .map(|frame| {
            frame["message"]["content"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

const CATCH_UP: &str = "Caught up on 1 message:\nUser: hello";

async fn claude_send(text: &str) -> (CatchUp, Vec<String>) {
    let sink = claude_sink();
    let shout = Path::new(PROJECT).join(".claude/commands/shout.md");
    let agent = ClaudeAdapter::new(sink.clone(), PROJECT, None)
        .with_file_probe(Arc::new(move |path| path == shout));
    agent.start(SessionStart::New).await.expect("start");
    let mut input = TurnInput::text(input_id(1), text);
    input.catch_up = Some(CATCH_UP.into());
    let catch_up = agent.send(input).await.expect("send");
    agent.shutdown().await;
    (catch_up, sent_texts(&sink))
}

/// #86: with a pending catch-up, a slash command is sent as a command,
/// never wrapped into the handover text.
#[tokio::test(start_paused = true)]
async fn slash_commands_stay_commands_with_a_pending_catch_up() {
    // A control command runs alone; the catch-up waits.
    assert_eq!(
        claude_send("/compact").await,
        (CatchUp::Deferred, vec!["/compact".to_owned()])
    );
    // A command without a file can't be expanded: sent as a command alone.
    assert_eq!(
        claude_send("/review the diff").await,
        (CatchUp::Deferred, vec!["/review the diff".to_owned()])
    );
    // A command with a file goes with the catch-up, as its full path.
    let (catch_up, texts) = claude_send("/shout hello").await;
    assert_eq!(catch_up, CatchUp::Sent);
    assert_eq!(
        texts,
        vec![format!(
            "{CATCH_UP}\n\nFollow the instructions in {PROJECT}/.claude/commands/shout.md with these arguments: hello"
        )]
    );
    // Plain text carries the catch-up first.
    assert_eq!(
        claude_send("hi").await,
        (CatchUp::Sent, vec![format!("{CATCH_UP}\n\nhi")])
    );
}

/// #162: the per-turn fact line never turns a command into a message. A
/// file-backed command still runs as Claude's own command, with its
/// arguments and frontmatter; only plain messages carry the line.
#[tokio::test(start_paused = true)]
async fn the_fact_line_leaves_slash_commands_alone() {
    const FACTS: &str = "[Aitvaras] You run on Server.";
    async fn send(text: &str) -> (CatchUp, Vec<String>) {
        let sink = claude_sink();
        let shout = Path::new(PROJECT).join(".claude/commands/shout.md");
        let agent = ClaudeAdapter::new(sink.clone(), PROJECT, None)
            .with_file_probe(Arc::new(move |path| path == shout));
        agent.start(SessionStart::New).await.expect("start");
        let mut input = TurnInput::text(input_id(1), text);
        input.facts = Some(FACTS.into());
        assert_eq!(
            agent.takes_facts(&input),
            matches!(text, "hi" | "/src/main.rs needs a fix")
        );
        let catch_up = agent.send(input).await.expect("send");
        agent.shutdown().await;
        (catch_up, sent_texts(&sink))
    }
    for command in ["/shout hello", "/compact", "/review the diff"] {
        assert_eq!(
            send(command).await,
            (CatchUp::None, vec![command.to_owned()])
        );
    }
    let path = "/src/main.rs needs a fix";
    assert_eq!(
        send(path).await,
        (CatchUp::None, vec![format!("{FACTS}\n\n{path}")])
    );
    assert_eq!(
        send("hi").await,
        (CatchUp::None, vec![format!("{FACTS}\n\nhi")])
    );
}

fn codex_sink() -> Arc<Sink> {
    codex_sink_with_turns(false)
}

fn codex_sink_with_turns(completes: bool) -> Arc<Sink> {
    Arc::new(Sink::new(move |frame| {
        let (Some(id), Some(method)) = (frame.get("id"), frame["method"].as_str()) else {
            return vec![];
        };
        let turn_id = format!("turn{id}");
        let result = match method {
            "account/read" => json!({ "account": { "type": "chatgpt" } }),
            "config/read" => json!({ "config": { "mcp_servers": { "own": { "command": "x" } } } }),
            "thread/start" | "thread/resume" => {
                json!({ "thread": { "id": "t1", "cliVersion": "0" }, "model": "m" })
            }
            "skills/list" => {
                json!({ "data": [{ "skills": [{ "name": "shout", "path": "/s/SKILL.md", "enabled": true }] }] })
            }
            "turn/start" => json!({ "turn": { "id": turn_id } }),
            _ => json!({}),
        };
        let mut reply = vec![json!({ "id": id, "result": result })];
        if method == "turn/start" {
            reply.push(json!({
                "method": "item/completed",
                "params": {
                    "threadId": "t1",
                    "turnId": turn_id,
                    "item": {
                        "id": format!("echo{id}"),
                        "type": "userMessage",
                        "clientId": frame["params"]["clientUserMessageId"],
                        "content": frame["params"]["input"]
                    }
                }
            }));
        }
        if completes && matches!(method, "turn/start" | "thread/compact/start") {
            reply.push(json!({
                "method": "turn/completed",
                "params": { "threadId": "t1", "turn": { "id": turn_id, "status": "completed" } }
            }));
        }
        reply
    }))
}

fn method_params(sink: &Sink, method: &str) -> Vec<Value> {
    sink.sent()
        .into_iter()
        .filter(|frame| frame["method"] == method)
        .map(|frame| frame["params"].clone())
        .collect()
}

#[tokio::test(start_paused = true)]
async fn codex_commands_with_a_pending_catch_up() {
    let sink = codex_sink();
    let agent = CodexAdapter::new(sink.clone(), codex_spec(PermissionPolicy::Auto));
    agent.start(SessionStart::New).await.unwrap();
    // Strict MCP: the home's own server is off for this thread.
    assert_eq!(
        method_params(&sink, "thread/start")[0]["config"],
        json!({ "mcp_servers": { "own": { "enabled": false } } })
    );
    let mut input = TurnInput::text(input_id(1), "/compact");
    input.catch_up = Some(CATCH_UP.into());
    assert_eq!(agent.send(input).await.unwrap(), CatchUp::Deferred);
    assert_eq!(method_params(&sink, "thread/compact/start").len(), 1);
    assert!(method_params(&sink, "turn/start").is_empty());
    agent.shutdown().await;

    let sink = codex_sink();
    let agent = CodexAdapter::new(sink.clone(), codex_spec(PermissionPolicy::Auto));
    agent.start(SessionStart::New).await.unwrap();
    let mut input = TurnInput::text(input_id(2), "please $shout hello");
    input.catch_up = Some(CATCH_UP.into());
    assert_eq!(agent.send(input).await.unwrap(), CatchUp::Sent);
    let items = &method_params(&sink, "turn/start")[0]["input"];
    assert_eq!(
        items[0]["text"],
        json!(format!("{CATCH_UP}\n\nplease /s/SKILL.md hello"))
    );
    assert_eq!(
        items[1],
        json!({ "type": "skill", "name": "shout", "path": "/s/SKILL.md" })
    );
    agent.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn codex_sends_resumed_context_with_the_first_model_turn_only() {
    use aitvaras_agents::transcript::Transcript;

    let sink = codex_sink_with_turns(true);
    let known = r#"{"title":"Build","text":"Use $shout and inspect @notes.md"}"#;
    let mut spec = codex_spec(PermissionPolicy::Auto);
    spec.first_turn_context = Some(known.into());
    let agent = CodexAdapter::new(sink.clone(), spec);
    agent
        .start(SessionStart::Resume {
            session: "t1".into(),
        })
        .await
        .unwrap();

    let mut transcript = Transcript::default();
    for (number, text) in [(1, "/compact"), (2, "What do I know?"), (3, "Thanks")] {
        let input = input_id(number);
        transcript.user_sent(input, text);
        agent.send(TurnInput::text(input, text)).await.unwrap();
        loop {
            let event = agent.next_event().await.expect("turn completes");
            transcript.apply(&event);
            if matches!(event, AgentEvent::TurnEnded { .. }) {
                break;
            }
        }
    }

    assert_eq!(method_params(&sink, "thread/compact/start").len(), 1);
    let starts = method_params(&sink, "turn/start");
    assert_eq!(starts.len(), 2);
    assert_eq!(
        starts[0]["input"],
        json!([{
            "type": "text", "text": format!("{known}\n\nWhat do I know?")
        }])
    );
    assert_eq!(
        starts[1]["input"],
        json!([{ "type": "text", "text": "Thanks" }])
    );
    assert!(
        !serde_json::to_string(transcript.rows())
            .unwrap()
            .contains("notes.md")
    );
    agent.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn context_additions_count_the_utf8_sent_to_each_cli() {
    let instructions = "Use résumé.";
    let facts = "Läuft hier.";
    let catch_up = "Résumé.";
    for kind in [Claude, Codex] {
        let agent: Box<dyn Agent> = match kind {
            Claude => {
                let mut spec = LaunchSpec::new(PROJECT, Profile::default_home("default"));
                spec.instructions = Some(instructions.into());
                Box::new(ClaudeAdapter::launched(claude_sink(), &spec, None))
            }
            Codex => {
                let mut spec = codex_spec(PermissionPolicy::Auto);
                spec.instructions = Some(instructions.into());
                Box::new(CodexAdapter::new(codex_sink(), spec))
            }
            AgentKind::Pi => unreachable!("in tests/pi.rs"),
        };
        agent.start(SessionStart::New).await.unwrap();
        let mut input = TurnInput::text(input_id(1), "Hello");
        input.facts = Some(facts.into());
        input.catch_up = Some(catch_up.into());
        assert_eq!(agent.send(input).await.unwrap(), CatchUp::Sent);
        agent.shutdown().await;
        let mut additions = Vec::new();
        while let Some(event) = agent.next_event().await {
            if let AgentEvent::ContextAdded { bytes } = event {
                additions.push(bytes);
            }
        }
        assert_eq!(
            additions,
            [
                instructions.len() as u64,
                format!("{facts}\n\n{catch_up}\n\n").len() as u64
            ],
            "{kind:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn failed_sends_do_not_count_context_additions() {
    use aitvaras_agents::{Transport, TransportError};
    use async_trait::async_trait;

    #[derive(Debug)]
    struct RefuseUserFrame(Arc<Sink>);

    #[async_trait]
    impl Transport for RefuseUserFrame {
        async fn send_line(&self, line: &str) -> Result<(), TransportError> {
            let frame: Value = serde_json::from_str(line).unwrap();
            if frame["type"] == "user" {
                return Err(TransportError::Closed);
            }
            self.0.send_line(line).await
        }

        async fn recv_line(&self) -> Result<Option<String>, TransportError> {
            self.0.recv_line().await
        }

        async fn close(&self) {
            self.0.close().await;
        }

        async fn exit_code(&self) -> Option<i32> {
            self.0.exit_code().await
        }
    }

    let claude = ClaudeAdapter::new(Arc::new(RefuseUserFrame(claude_sink())), PROJECT, None);
    let refused = std::sync::atomic::AtomicBool::new(false);
    let codex = Arc::new(Sink::new(move |frame| {
        let Some(id) = frame.get("id") else {
            return vec![];
        };
        let result = match frame["method"].as_str() {
            Some("account/read") => json!({ "account": { "type": "chatgpt" } }),
            Some("thread/start") => json!({ "thread": { "id": "test-thread" } }),
            Some("turn/start") => {
                if !refused.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    return vec![json!({
                        "id": id, "error": { "code": -32602, "message": "Input refused" }
                    })];
                }
                // Omit clientId to exercise the adapter's ordered echo fallback.
                return vec![
                    json!({ "id": id, "result": { "turn": { "id": "turn1" } } }),
                    json!({
                        "method": "item/completed",
                        "params": {
                            "threadId": "test-thread", "turnId": "turn1",
                            "item": { "id": "echo", "type": "userMessage", "content": frame["params"]["input"] }
                        }
                    }),
                ];
            }
            _ => json!({}),
        };
        vec![json!({ "id": id, "result": result })]
    }));
    let mut spec = codex_spec(PermissionPolicy::Auto);
    let first_turn_context = "Quoted memory.";
    spec.first_turn_context = Some(first_turn_context.into());
    let codex = CodexAdapter::new(codex, spec);

    for agent in [&claude as &dyn Agent, &codex] {
        agent.start(SessionStart::New).await.unwrap();
        let mut input = TurnInput::text(input_id(1), "Hello");
        input.facts = Some("Example project.".into());
        assert!(agent.send(input).await.is_err());
        let next_facts = "Another fact.";
        let mut expected = Vec::new();
        if agent.kind() == Codex {
            let mut input = TurnInput::text(input_id(2), "Try again");
            input.facts = Some(next_facts.into());
            agent.send(input).await.unwrap();
            expected.push(AgentEvent::InputAccepted { input: input_id(2) });
            expected.push(AgentEvent::ContextAdded {
                bytes: (next_facts.len() + 2 + first_turn_context.len() + 2) as u64,
            });
        }
        agent.shutdown().await;
        let mut actual = Vec::new();
        while let Some(event) = agent.next_event().await {
            if matches!(
                event,
                AgentEvent::InputAccepted { .. } | AgentEvent::ContextAdded { .. }
            ) {
                actual.push(event);
            }
        }
        assert_eq!(actual, expected, "{:?}", agent.kind());
    }
}

#[tokio::test(start_paused = true)]
async fn codex_counts_plan_follow_through_after_pre_turn_compaction() {
    use aitvaras_testkit::fixture::{Entry, Fixture};

    let mut fixture = Fixture::named("codex", "plan");
    let (index, echo) = fixture
        .entries
        .iter()
        .enumerate()
        .find_map(|(index, entry)| {
            let Entry::Recv(frame) = entry else {
                return None;
            };
            (frame["method"] == "item/started"
                && frame["params"]["item"]["content"][0]["text"] == "Implement the approved plan.")
                .then_some((index, frame.clone()))
        })
        .unwrap();
    fixture.entries.splice(
        index..index,
        ["item/started", "item/completed"].map(|method| {
            Entry::Recv(json!({
                "method": method,
                "params": {
                    "threadId": echo["params"]["threadId"],
                    "turnId": echo["params"]["turnId"],
                    "item": { "id": "pre-turn-compaction", "type": "contextCompaction" }
                }
            }))
        }),
    );
    let scenario = scenario::find(Codex, "plan").unwrap();
    let run = common::replay_fixture(Codex, &fixture, &scenario).await;
    let after_boundary = run
        .events
        .iter()
        .skip_while(|event| !matches!(event, AgentEvent::Compacted { .. }));
    let additions: Vec<_> = after_boundary
        .filter_map(|event| match event {
            AgentEvent::ContextAdded { bytes } => Some(*bytes),
            _ => None,
        })
        .collect();
    assert_eq!(additions, ["Implement the approved plan.".len() as u64]);
    assert!(
        !run.transcript
            .rows()
            .iter()
            .any(|row| matches!(row, Row::User { text, .. }
        if text == "Implement the approved plan."))
    );
}

/// A usage-limit stop ends the turn as a usage limit with the reset time,
/// so auto-continue can offer itself.
#[tokio::test(start_paused = true)]
async fn usage_limit_stops() {
    for (kind, resets_at, limit) in [
        (Claude, Some(1_796_241_600), Some("5-hour limit")),
        (Codex, None, None),
    ] {
        let scenario = Scenario {
            name: "usage-limit",
            agent: kind,
            policy: PermissionPolicy::Auto,
            steps: vec![
                Step::Send {
                    input: 1,
                    text: "Reply with the single word: pong.",
                    catch_up: None,
                },
                Step::Until(Wait::TurnEnded),
            ],
            files: vec![],
        };
        let run = replay_with(kind, "usage-limit", &scenario).await;
        assert_eq!(
            turn_ends(&run.events),
            vec![(
                vec![input_id(1)],
                TurnOutcome::UsageLimit {
                    resets_at,
                    limit: limit.map(str::to_owned)
                },
                false
            )],
            "{kind:?}"
        );
    }
}

/// Codex's stop doesn't say which limit it was. It takes the name of one
/// that is used up now and counts for the chat's model, and no other.
#[tokio::test(start_paused = true)]
async fn a_codex_stop_is_named_after_a_limit_that_holds() {
    use aitvaras_testkit::fixture::{Entry, Fixture};
    use aitvaras_testkit::replay::{End, Replay};

    let later = 4_000_000_000_u64;
    let window = |resets_at: u64| {
        json!({ "limitId": "codex",
            "primary": { "usedPercent": 100, "windowDurationMins": 300, "resetsAt": resets_at },
            "secondary": { "usedPercent": 60, "windowDurationMins": 10080, "resetsAt": later } })
    };
    let own = |name: &str| {
        json!({ "limitId": "own", "limitName": name,
            "primary": { "usedPercent": 100, "windowDurationMins": 300, "resetsAt": later } })
    };
    for (limits, expected) in [
        (window(later), Some("5-hour limit")),
        (window(1000), None),
        // The recorded chat runs gpt-6-luna.
        (own("Luna"), Some("Luna limit")),
        (own("Spark"), None),
    ] {
        let mut fixture = Fixture::named("codex", "usage-limit");
        let stop = fixture
            .entries
            .iter()
            .position(|entry| matches!(entry, Entry::Recv(frame) if frame["method"] == "error"))
            .unwrap();
        let update = json!({ "method": "account/rateLimits/updated",
            "params": { "rateLimits": limits } });
        fixture.entries.insert(stop, Entry::Recv(update));
        let replay = Arc::new(Replay::new(&fixture, End::Exit));
        let agent = CodexAdapter::new(replay, codex_spec(PermissionPolicy::Auto));
        agent.start(SessionStart::New).await.unwrap();
        let input = TurnInput::text(input_id(1), "Reply with the single word: pong.");
        agent.send(input).await.unwrap();
        let outcome = loop {
            let event = agent.next_event().await.unwrap();
            if let AgentEvent::TurnEnded { outcome, .. } = event {
                break outcome;
            }
        };
        assert_eq!(
            outcome,
            TurnOutcome::UsageLimit {
                resets_at: expected.map(|_| later),
                limit: expected.map(str::to_owned),
            }
        );
    }
}

/// Codex's approvals are answered: accept lets the command run, decline
/// reaches Codex and the turn goes on. These replay hand-written
/// recordings of a command that asks (#127); in Auto, Codex runs with
/// `untrusted` like in Ask (D14).
#[tokio::test(start_paused = true)]
async fn codex_approvals_are_answered() {
    for (fixture, reply, then) in [
        ("approval-unsandboxed", Reply::Allow, Reply::Allow),
        (
            "denied-unsandboxed",
            Reply::Deny("Not now, the user wants to review first."),
            Reply::Deny("Not now."),
        ),
    ] {
        let scenario = Scenario {
            name: "approval",
            agent: Codex,
            policy: PermissionPolicy::Auto,
            steps: vec![
                Step::Send {
                    input: 1,
                    text: "Run the shell command `curl -sI https://example.com` (it needs network access, so request it), then say done.",
                    catch_up: None,
                },
                Step::Until(Wait::Request),
                Step::Answer(reply),
                Step::AnswerAllUntilEnd(then),
            ],
            files: vec![],
        };
        let run = replay_with(Codex, fixture, &scenario).await;
        assert!(
            run.events
                .iter()
                .any(|event| matches!(event, AgentEvent::Request { .. })),
            "{fixture}: Codex asked"
        );
        assert_eq!(turn_ends(&run.events).len(), 1, "{fixture}: the turn ended");
    }
}

/// A CLI-started turn (a wake-up) gets an autonomous marker, not a user
/// bubble.
#[tokio::test(start_paused = true)]
async fn cli_started_turns_are_autonomous() {
    let run = replay_scenario(Claude, "cli-started").await;
    let started: Vec<_> = run
        .events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::TurnStarted { origin } => Some(origin.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        started,
        vec![
            aitvaras_agents::TurnOrigin::User,
            aitvaras_agents::TurnOrigin::Autonomous(aitvaras_agents::WakeReason::Wakeup)
        ]
    );
    let users = run
        .transcript
        .rows()
        .iter()
        .filter(|row| matches!(row, Row::User { .. }))
        .count();
    assert_eq!(users, 1);
}

/// The transcript comes only from the live stream: replaying the same
/// fixture twice gives the same rows (no native files involved).
#[tokio::test(start_paused = true)]
async fn transcript_is_deterministic() {
    let a = replay_scenario(Codex, "plan").await;
    let b = replay_scenario(Codex, "plan").await;
    assert_eq!(a.transcript.rows(), b.transcript.rows());
}

/// Failure paths of answers and actions.
#[tokio::test(start_paused = true)]
async fn bogus_ids_and_wrong_answers_are_rejected() {
    let sink = claude_sink();
    let agent = ClaudeAdapter::new(sink, PROJECT, None);
    agent.start(SessionStart::New).await.unwrap();
    let bogus = aitvaras_agents::RequestId("nope".into());
    assert!(
        agent
            .answer(&bogus, aitvaras_agents::Answer::ApprovePlan)
            .await
            .is_err()
    );
    // Nothing runs, so there is nothing to interrupt.
    assert!(agent.interrupt().await.is_err());
    assert!(agent.set_policy(PermissionPolicy::Lockdown).await.is_err());
    agent.shutdown().await;
}

/// A plan card answered with the wrong kind of answer is refused, and the
/// request stays open.
#[tokio::test(start_paused = true)]
async fn plan_needs_a_plan_answer() {
    let fixture = aitvaras_testkit::Fixture::named("claude", "plan");
    let (agent, _replay) =
        common::adapter(AgentKind::Claude, &fixture, PermissionPolicy::Plan, &[]);
    agent.start(SessionStart::New).await.unwrap();
    let plan = scenario::find(Claude, "plan").unwrap();
    let Step::Send { text, .. } = plan.steps[0] else {
        panic!()
    };
    agent
        .send(TurnInput::text(input_id(1), text))
        .await
        .unwrap();
    let id = loop {
        match agent.next_event().await {
            Some(AgentEvent::Request {
                id,
                kind: aitvaras_agents::RequestKind::Plan { .. },
                ..
            }) => break id,
            Some(_) => {}
            None => panic!("no plan request"),
        }
    };
    let wrong = agent
        .answer(&id, aitvaras_agents::Answer::Answers(Default::default()))
        .await;
    assert!(wrong.is_err());
    // The right answer still works.
    agent
        .answer(&id, aitvaras_agents::Answer::ApprovePlan)
        .await
        .unwrap();
    agent.shutdown().await;
}

#[test]
fn denied_status_carries_the_reason() {
    let status = ToolStatus::Denied { reason: "r".into() };
    assert_eq!(
        serde_json::to_value(status).unwrap(),
        json!({ "denied": { "reason": "r" } })
    );
}

fn last_answer(run: &aitvaras_testkit::scenario::Run) -> String {
    run.transcript
        .rows()
        .iter()
        .rev()
        .find_map(|row| match row {
            Row::Assistant { text, .. } => Some(text.to_lowercase()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Resume continues the native session in a new process; a fork after turn
/// 1 drops what turn 2 said (editing a sent message, #76).
#[tokio::test(start_paused = true)]
async fn resume_and_fork_are_native() {
    for kind in [Claude, Codex] {
        let run = replay_scenario(kind, "resume").await;
        assert!(last_answer(&run).contains("kiwi"), "{kind:?}");
        let sessions: Vec<_> = run
            .events
            .iter()
            .filter(|event| matches!(event, AgentEvent::SessionStarted { .. }))
            .collect();
        assert!(!sessions.is_empty(), "{kind:?}");

        let run = replay_scenario(kind, "fork").await;
        let answer = last_answer(&run);
        assert!(
            answer.contains("apple") && !answer.contains("pear"),
            "{kind:?}: {answer}"
        );
        // Every completed turn offers a fork point.
        let points: Vec<_> = run
            .events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::TurnEnded { fork_point, .. } => Some(fork_point.is_some()),
                _ => None,
            })
            .collect();
        assert_eq!(points, vec![true, true, true], "{kind:?}");
    }
}

/// A policy change reaches the CLI at the next turn: Claude switches its
/// permission mode, Codex starts the next turn with a plan card. Codex
/// asks Aitvaras for every command in Auto already (D14, #251), so its
/// approval policy stays `untrusted`. The sandbox stays the same
/// (Aitvaras's, with Codex's own off; D31).
#[tokio::test(start_paused = true)]
async fn policy_switch_applies_at_the_next_turn() {
    let fixture = aitvaras_testkit::Fixture::named("claude", "policy-switch");
    let sent: Vec<Value> = fixture
        .entries
        .iter()
        .filter_map(|entry| match entry {
            aitvaras_testkit::Entry::Send(frame) => Some(frame.clone()),
            aitvaras_testkit::Entry::Recv(_) => None,
        })
        .collect();
    assert!(
        sent.iter()
            .any(|frame| frame["request"]["subtype"] == "set_permission_mode"
                && frame["request"]["mode"] == "plan")
    );
    let run = replay_scenario(Claude, "policy-switch").await;
    assert!(run.events.iter().any(|event| matches!(
        event,
        AgentEvent::Request {
            kind: aitvaras_agents::RequestKind::Plan { .. },
            ..
        }
    )));

    let fixture = aitvaras_testkit::Fixture::named("codex", "policy-switch");
    let turns: Vec<(Value, Value)> = fixture
        .entries
        .iter()
        .filter_map(|entry| match entry {
            aitvaras_testkit::Entry::Send(frame) if frame["method"] == "turn/start" => Some((
                frame["params"]["approvalPolicy"].clone(),
                frame["params"]["sandboxPolicy"].clone(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        turns,
        vec![
            (json!("untrusted"), json!({ "type": "dangerFullAccess" })),
            (json!("untrusted"), json!({ "type": "dangerFullAccess" })),
        ]
    );
    let run = replay_scenario(Codex, "policy-switch").await;
    assert!(run.transcript.rows().iter().any(|row| matches!(
        row,
        Row::Card {
            kind: aitvaras_agents::RequestKind::Plan { .. },
            answered: true,
            ..
        }
    )));
}

/// Live command output: Codex streams it; the final output completes the
/// row even though Codex never streams the first chunk.
#[tokio::test(start_paused = true)]
async fn live_command_output() {
    let run = replay_scenario(Codex, "live-output").await;
    assert!(
        run.events
            .iter()
            .any(|event| matches!(event, AgentEvent::ToolOutput { .. }))
    );
    let output = run.transcript.rows().iter().find_map(|row| match row {
        Row::Tool { output, .. } => Some(output.clone()),
        _ => None,
    });
    assert_eq!(output.as_deref(), Some("tick 1\ntick 2\ntick 3\n"));
}

/// Both CLIs say when they can't reach their provider or it fails, and go
/// on trying. The frames are as Claude Code 2.1 sends them and as Codex's
/// schema describes them. Only other news counts as a sign of life.
#[tokio::test]
async fn retries_are_reported_and_are_no_sign_of_life() {
    use aitvaras_agents::RetryCause::{Network, Provider};

    async fn causes(agent: &dyn Agent, count: usize) -> Vec<aitvaras_agents::RetryCause> {
        let mut causes = Vec::new();
        while causes.len() < count {
            if let AgentEvent::Retrying { cause } = agent.next_event().await.unwrap() {
                causes.push(cause);
            }
        }
        causes
    }

    let base = claude_sink();
    let sink = Arc::new(Sink::new({
        let frames = |frame: &Value| {
            let retry = |status: Value, error: &str| {
                json!({ "type": "system", "subtype": "api_retry", "attempt": 1, "max_retries": 10,
                    "retry_delay_ms": 540, "error_status": status, "error": error })
            };
            vec![
                frame.clone(),
                retry(Value::Null, "unknown"),
                retry(json!(529), "overloaded"),
            ]
        };
        move |frame| {
            if frame["type"] == "user" {
                frames(frame)
            } else {
                base.reply(frame)
            }
        }
    }));
    let claude = ClaudeAdapter::new(sink, PROJECT, None);
    claude.start(SessionStart::New).await.unwrap();
    claude
        .send(TurnInput::text(input_id(1), "hi"))
        .await
        .unwrap();
    assert_eq!(causes(&claude, 2).await, [Network, Provider]);
    let sign = claude.last_sign().unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert_eq!(claude.last_sign(), Some(sign));

    let base = codex_sink();
    let codex = Arc::new(Sink::new(move |frame| {
        let mut reply = base.reply(frame);
        if frame["method"] == "turn/start" {
            let turn = reply[0]["result"]["turn"]["id"].clone();
            for info in [
                json!({ "responseStreamDisconnected": { "httpStatusCode": null } }),
                json!({ "responseStreamConnectionFailed": { "httpStatusCode": 503 } }),
                json!("serverOverloaded"),
                Value::Null,
            ] {
                reply.push(json!({ "method": "error", "params": {
                    "threadId": "t1", "turnId": turn, "willRetry": true,
                    "error": { "message": "Reconnecting... 1/5", "codexErrorInfo": info }
                } }));
            }
        }
        reply
    }));
    let codex = CodexAdapter::new(codex, codex_spec(PermissionPolicy::Auto));
    codex.start(SessionStart::New).await.unwrap();
    codex
        .send(TurnInput::text(input_id(1), "hi"))
        .await
        .unwrap();
    assert_eq!(
        causes(&codex, 4).await,
        [Network, Provider, Provider, Provider]
    );
    assert!(codex.last_sign().is_some());
}

/// Codex sends a summary as headings, one part each, without a break.
#[tokio::test]
async fn codex_reasoning_headings_stay_apart() {
    let base = codex_sink();
    let sink = Arc::new(Sink::new(move |frame| {
        let mut reply = base.reply(frame);
        if frame["method"] == "turn/start" {
            let turn = reply[0]["result"]["turn"]["id"].clone();
            for (item, part, delta) in [
                ("r1", 0, "**Read"),
                ("r1", 0, "ing**"),
                ("r1", 1, "**Checking**"),
                ("r2", 1, "**Fixing**"),
            ] {
                reply.push(
                    json!({ "method": "item/reasoning/summaryTextDelta", "params": {
                    "threadId": "t1", "turnId": turn, "itemId": item, "summaryIndex": part,
                    "delta": delta } }),
                );
            }
        }
        reply
    }));
    let codex = CodexAdapter::new(sink, codex_spec(PermissionPolicy::Auto));
    codex.start(SessionStart::New).await.unwrap();
    codex
        .send(TurnInput::text(input_id(1), "hi"))
        .await
        .unwrap();
    let mut thinking = String::new();
    while !thinking.ends_with("Fixing**") {
        if let AgentEvent::ThinkingDelta { text, .. } = codex.next_event().await.unwrap() {
            thinking.push_str(&text);
        }
    }
    assert_eq!(thinking, "**Reading**\n**Checking**\n**Fixing**");
}

/// What Codex tells about a resumed thread comes from its own history: no
/// answer from the provider yet (chat.md, "After a network outage").
#[tokio::test(start_paused = true)]
async fn a_resumed_codex_thread_is_no_answer() {
    use aitvaras_testkit::fixture::{Entry, Fixture};

    let mut fixture = Fixture::named("codex", "resume");
    let sends = |entry: &Entry, method: &str| matches!(entry, Entry::Send(frame) if frame["method"] == method);
    let second = fixture
        .entries
        .iter()
        .rposition(|entry| sends(entry, "initialize"))
        .unwrap();
    fixture.entries.drain(..second);
    let turn = fixture
        .entries
        .iter()
        .position(|entry| sends(entry, "turn/start"))
        .unwrap();
    fixture.entries.truncate(turn);
    assert!(fixture.entries.iter().any(
        |entry| matches!(entry, Entry::Recv(frame) if frame["method"] == "thread/tokenUsage/updated")
    ));
    let (session, policy) = fixture
        .entries
        .iter()
        .find_map(|entry| match entry {
            Entry::Send(frame) if frame["method"] == "thread/resume" => {
                Some(frame["params"]["threadId"].as_str().unwrap().to_owned())
            }
            _ => None,
        })
        .map(|session| (session, scenario::find(Codex, "resume").unwrap().policy))
        .unwrap();
    let (agent, replay) = common::adapter(Codex, &fixture, policy, &[]);
    agent.start(SessionStart::Resume { session }).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    assert_eq!(replay.problems(), Vec::<String>::new());
    assert!(agent.last_sign().is_some());
    assert!(agent.last_answer().is_none());
}

/// `fixture` up to the first message, followed by `frames`.
async fn after_start(kind: AgentKind, frames: Vec<Value>) -> Box<dyn Agent> {
    use aitvaras_testkit::fixture::{Entry, Fixture};

    let (name, scenario) = match kind {
        Claude => ("claude", "live-output"),
        _ => ("codex", "live-output"),
    };
    let mut fixture = Fixture::named(name, scenario);
    let message = fixture
        .entries
        .iter()
        .position(|entry| {
            matches!(entry, Entry::Send(frame) if frame["method"] == "turn/start" || frame["type"] == "user")
        })
        .expect("the first message");
    fixture.entries.truncate(message);
    fixture.entries.extend(frames.into_iter().map(Entry::Recv));
    let policy = scenario::find(kind, scenario).expect("the scenario").policy;
    let (agent, replay) = common::adapter(kind, &fixture, policy, &[]);
    agent.start(SessionStart::New).await.expect("the start");
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    assert_eq!(replay.problems(), Vec::<String>::new());
    agent
}

/// Such work ends with the process, so nothing restarts it by itself
/// (chat.md, "After a network outage").
#[tokio::test(start_paused = true)]
async fn a_command_that_outlives_its_turn_is_background_work() {
    let turn = |method: &str, id: &str, status: &str| json!({ "method": method, "params": { "turn": { "id": id, "status": status } } });
    let item = |method: &str, kind: &str| {
        json!({ "method": method, "params": { "turnId": "t1", "item": {
            "id": "c1", "type": kind, "command": "make", "status": "inProgress" } } })
    };
    let two_turns = |kind: &str| {
        vec![
            turn("turn/started", "t1", "inProgress"),
            item("item/started", kind),
            turn("turn/completed", "t1", "completed"),
            turn("turn/started", "t2", "inProgress"),
        ]
    };
    let mut frames = two_turns("commandExecution");
    assert!(
        after_start(Codex, frames.clone())
            .await
            .works_in_background()
    );
    frames.push(item("item/completed", "commandExecution"));
    assert!(!after_start(Codex, frames).await.works_in_background());

    // A subagent works on in its own thread after the call that started it.
    let child = |method: &str| {
        json!({ "method": method, "params": { "threadId": "child",
            "turn": { "id": "c-t1", "status": "completed" } } })
    };
    let mut frames = vec![
        turn("turn/started", "t1", "inProgress"),
        item("item/started", "collabAgentToolCall"),
        item("item/completed", "collabAgentToolCall"),
        child("turn/started"),
        turn("turn/completed", "t1", "failed"),
    ];
    assert!(
        after_start(Codex, frames.clone())
            .await
            .works_in_background()
    );
    frames.push(child("turn/completed"));
    assert!(
        !after_start(Codex, frames.clone())
            .await
            .works_in_background()
    );
    // And so does a command of its own.
    let own = |method: &str| {
        let mut frame = item(method, "commandExecution");
        frame["params"]["threadId"] = json!("child");
        frame
    };
    frames.push(own("item/started"));
    assert!(
        after_start(Codex, frames.clone())
            .await
            .works_in_background()
    );
    frames.push(own("item/completed"));
    assert!(!after_start(Codex, frames).await.works_in_background());

    // Stopped at its card, a command never ran.
    let asks = json!({ "id": 99, "method": "item/commandExecution/requestApproval",
        "params": { "turnId": "t1", "itemId": "c1", "command": "make" } });
    let frames = vec![
        turn("turn/started", "t1", "inProgress"),
        item("item/started", "commandExecution"),
        asks,
        turn("turn/completed", "t1", "interrupted"),
    ];
    assert!(!after_start(Codex, frames).await.works_in_background());

    // A search never outlives it, also when its end got lost.
    let search = after_start(Codex, two_turns("webSearch")).await;
    assert!(!search.works_in_background());

    let task = |subtype: &str| {
        json!({ "type": "system", "subtype": subtype, "task_id": "b1", "tool_use_id": "c1",
            "is_backgrounded": true })
    };
    let mut frames = vec![task("task_started")];
    assert!(
        after_start(Claude, frames.clone())
            .await
            .works_in_background()
    );
    frames.push(task("task_notification"));
    assert!(!after_start(Claude, frames).await.works_in_background());
}

/// A resumed thread with a goal starts its turn before the start is done.
#[tokio::test(start_paused = true)]
async fn the_chats_own_early_turn_is_no_subagent() {
    use aitvaras_testkit::fixture::{Entry, Fixture};

    let mut fixture = Fixture::named("codex", "live-output");
    let sends = |entry: &Entry, method: &str| matches!(entry, Entry::Send(frame) if frame["method"] == method);
    let turn = fixture
        .entries
        .iter()
        .position(|entry| sends(entry, "turn/start"))
        .unwrap();
    fixture.entries.truncate(turn);
    let (answer, thread) = fixture
        .entries
        .iter()
        .enumerate()
        .find_map(|(index, entry)| match entry {
            Entry::Recv(frame) => frame["result"]["thread"]["id"]
                .as_str()
                .map(|id| (index, id.to_owned())),
            Entry::Send(_) => None,
        })
        .unwrap();
    let started = json!({ "method": "turn/started", "params": { "threadId": thread,
        "turn": { "id": "t1", "status": "inProgress" } } });
    fixture.entries.insert(answer + 1, Entry::Recv(started));
    let policy = scenario::find(Codex, "live-output").unwrap().policy;
    let (agent, replay) = common::adapter(Codex, &fixture, policy, &[]);
    agent.start(SessionStart::New).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    assert_eq!(replay.problems(), Vec::<String>::new());
    assert!(!agent.works_in_background());
}

/// Codex counts its requests from the start again in each process. An answer
/// to a question of the process before names nothing in this one (#708).
#[tokio::test(start_paused = true)]
async fn an_answer_for_an_earlier_codex_process_reaches_no_question() {
    let mut asked = Vec::new();
    for _ in 0..2 {
        let sink = codex_sink();
        let agent = CodexAdapter::new(sink.clone(), codex_spec(PermissionPolicy::Auto));
        agent.start(SessionStart::New).await.unwrap();
        agent
            .send(TurnInput::text(input_id(1), "go"))
            .await
            .unwrap();
        sink.push(json!({
            "id": 0, "method": "item/tool/requestUserInput",
            "params": { "threadId": "t1", "turnId": "turn", "itemId": "i", "questions": [{
                "id": "q", "header": "Which", "question": "Which one?",
                "options": [{ "label": "A", "description": "" }]
            }] }
        }));
        let request = loop {
            match agent.next_event().await.unwrap() {
                AgentEvent::Request { id, .. } => break id,
                _ => {}
            }
        };
        asked.push((agent, sink, request));
    }
    let (_, _, earlier) = &asked[0];
    let (agent, sink, now) = &asked[1];
    assert_ne!(earlier, now);
    let answer =
        || aitvaras_agents::Answer::Answers([("q".to_owned(), vec!["A".to_owned()])].into());
    assert!(agent.answer(earlier, answer()).await.is_err());
    agent.answer(now, answer()).await.unwrap();
    let answered = sink.sent().pop().unwrap();
    assert_eq!(answered["id"], 0, "under Codex's own number");
}

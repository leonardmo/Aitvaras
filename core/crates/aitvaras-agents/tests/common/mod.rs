//! Replaying fixtures through the real adapters.

// Each test binary uses a different part of this module.
#![allow(dead_code)]

use std::sync::Arc;

use aitvaras_agents::claude::ClaudeAdapter;
use aitvaras_agents::codex::CodexAdapter;
use aitvaras_agents::launch::{LaunchSpec, Profile};
use aitvaras_agents::{Agent, AgentEvent, AgentKind, PermissionPolicy, SessionStart};
use aitvaras_testkit::record::CODEX_MODEL;
use aitvaras_testkit::scenario::{self, PROJECT, Run, Scenario};
use aitvaras_testkit::{End, Fixture, Replay};
use serde_json::{Value, json};

pub fn codex_spec(policy: PermissionPolicy) -> LaunchSpec {
    let mut spec = LaunchSpec::new(PROJECT, Profile::default_home("default"));
    spec.policy = policy;
    spec.model = Some(CODEX_MODEL.into());
    spec.effort = Some("low".into());
    spec
}

pub fn adapter(
    kind: AgentKind,
    fixture: &Fixture,
    policy: PermissionPolicy,
    files: &[(&'static str, &'static str)],
) -> (Box<dyn Agent>, Arc<Replay>) {
    // The project folder as the recording saw it, without touching the disk.
    let paths: Vec<std::path::PathBuf> = files
        .iter()
        .map(|(path, _)| std::path::Path::new(PROJECT).join(path))
        .collect();
    let probe: aitvaras_agents::claude::FileProbe =
        Arc::new(move |path| paths.iter().any(|known| known == path));
    let replay = Arc::new(Replay::new(fixture, End::Hang));
    let agent: Box<dyn Agent> = match kind {
        AgentKind::Claude => {
            Box::new(ClaudeAdapter::new(replay.clone(), PROJECT, None).with_file_probe(probe))
        }
        AgentKind::Codex => Box::new(CodexAdapter::new(replay.clone(), codex_spec(policy))),
    };
    (agent, replay)
}

/// Run the recorded scenario against its fixture. Fails on any frame the
/// adapter sent that the recording doesn't have.
pub async fn replay_scenario(kind: AgentKind, name: &str) -> Run {
    let scenario =
        scenario::find(kind, name).unwrap_or_else(|| panic!("no scenario {kind:?}/{name}"));
    replay_with(kind, name, &scenario).await
}

pub async fn replay_with(kind: AgentKind, name: &str, scenario: &Scenario) -> Run {
    let agent_dir = match kind {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
    };
    let fixture = Fixture::named(agent_dir, name);
    let (agent, replay) = adapter(kind, &fixture, scenario.policy, &scenario.files);
    agent.start(SessionStart::New).await.expect("start");
    let run = scenario::run(agent.as_ref(), scenario).await;
    assert_eq!(run.failures, Vec::<String>::new(), "scenario failed");
    let unsent: Vec<String> = replay
        .problems()
        .into_iter()
        .filter(|problem| !problem.contains("never delivered"))
        .collect();
    assert_eq!(
        unsent,
        Vec::<String>::new(),
        "frames differ from the recording"
    );
    agent.shutdown().await;
    run
}

/// A readable, stable digest of the events for snapshots: deltas merged,
/// setup reduced to what matters.
pub fn digest(events: &[AgentEvent]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for event in events {
        let value = match event {
            AgentEvent::Setup(setup) => {
                json!({ "event": "setup", "model": setup.model, "mcp_servers": setup.mcp_servers })
            }
            AgentEvent::TextDelta { text, .. } | AgentEvent::ThinkingDelta { text, .. } => {
                let kind = if matches!(event, AgentEvent::TextDelta { .. }) {
                    "text_delta"
                } else {
                    "thinking_delta"
                };
                if let Some(last) = out.last_mut()
                    && last["event"] == kind
                {
                    let merged = format!("{}{text}", last["text"].as_str().unwrap_or_default());
                    last["text"] = json!(merged);
                    continue;
                }
                json!({ "event": kind, "text": text })
            }
            AgentEvent::ToolOutput { call, text } => {
                if let Some(last) = out.last_mut()
                    && last["event"] == "tool_output"
                    && last["call"] == json!(call)
                {
                    let merged = format!("{}{text}", last["text"].as_str().unwrap_or_default());
                    last["text"] = json!(merged);
                    continue;
                }
                json!({ "event": "tool_output", "call": call, "text": text })
            }
            other => serde_json::to_value(other).unwrap_or(Value::Null),
        };
        out.push(value);
    }
    out
}

pub fn snapshot(run: &Run) -> Value {
    json!({ "events": digest(&run.events), "rows": run.transcript.rows() })
}

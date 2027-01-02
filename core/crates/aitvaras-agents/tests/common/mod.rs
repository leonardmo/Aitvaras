//! Replaying fixtures through the real adapters.

// Each test binary uses a different part of this module.
#![allow(dead_code)]

use std::sync::Arc;

use aitvaras_agents::claude::ClaudeAdapter;
use aitvaras_agents::codex::CodexAdapter;
use aitvaras_agents::launch::{LaunchSpec, Profile};
use aitvaras_agents::pi::PiAdapter;
use aitvaras_agents::{Agent, AgentEvent, AgentKind, PermissionPolicy, SessionStart};
use aitvaras_testkit::record::{CODEX_MODEL, meta_name, pi_access};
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

pub fn pi_spec(policy: PermissionPolicy) -> LaunchSpec {
    let mut spec = LaunchSpec::new(PROJECT, Profile::default_home("default"));
    spec.policy = policy;
    spec.model_access = Some(pi_access());
    spec
}

pub fn adapter(
    kind: AgentKind,
    fixture: &Fixture,
    policy: PermissionPolicy,
    files: &[(&'static str, &'static str)],
) -> (Box<dyn Agent>, Arc<Replay>) {
    let replay = Arc::new(Replay::new(fixture, End::Hang));
    (build(kind, replay.clone(), policy, files), replay)
}

fn build(
    kind: AgentKind,
    transport: Arc<dyn aitvaras_agents::Transport>,
    policy: PermissionPolicy,
    files: &[(&'static str, &'static str)],
) -> Box<dyn Agent> {
    // The project folder as the recording saw it, without touching the disk.
    let paths: Vec<std::path::PathBuf> = files
        .iter()
        .map(|(path, _)| std::path::Path::new(PROJECT).join(path))
        .collect();
    let probe: aitvaras_agents::claude::FileProbe =
        Arc::new(move |path| paths.iter().any(|known| known == path));
    match kind {
        AgentKind::Claude => Box::new(
            ClaudeAdapter::new(transport, PROJECT, None)
                .with_file_probe(probe)
                .with_policy(policy),
        ),
        AgentKind::Codex => Box::new(
            CodexAdapter::new(transport, codex_spec(policy)).with_process(uuid::Uuid::nil()),
        ),
        AgentKind::Pi => Box::new(PiAdapter::new(transport, pi_spec(policy))),
    }
}

/// Run the recorded scenario against its fixture. Fails on any frame the
/// adapter sent that the recording doesn't have.
pub async fn replay_scenario(kind: AgentKind, name: &str) -> Run {
    let scenario =
        scenario::find(kind, name).unwrap_or_else(|| panic!("no scenario {kind:?}/{name}"));
    replay_with(kind, name, &scenario).await
}

pub async fn replay_with(kind: AgentKind, name: &str, scenario: &Scenario) -> Run {
    let fixture = Fixture::named(meta_name(kind), name);
    replay_fixture(kind, &fixture, scenario).await
}

pub async fn replay_fixture(kind: AgentKind, fixture: &Fixture, scenario: &Scenario) -> Run {
    let replay = Arc::new(Replay::new(fixture, End::Hang));
    let files = scenario.files.clone();
    let policy = scenario.policy;
    let launcher = |start: SessionStart| {
        let transport = Arc::new(aitvaras_testkit::replay::Process(Arc::clone(&replay)));
        let agent = build(kind, transport, policy, &files);
        Box::pin(async move {
            agent
                .start(start)
                .await
                .map_err(|error| error.to_string())?;
            Ok(agent)
        })
            as std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<Box<dyn Agent>, String>> + Send>,
            >
    };
    let run = scenario::run(&launcher, scenario).await;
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
    let mut all = json!({ "events": digest(&run.events), "rows": run.transcript.rows() });
    same_calls(&mut all);
    all
}

/// The Pi adapter's own part of a call's ID differs in every launch.
fn same_calls(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(same_calls),
        Value::Object(map) => {
            if let Some(Value::String(call)) = map.get_mut("call")
                && let Some(at) = call.find('~')
            {
                call.truncate(at);
            }
            map.values_mut().for_each(same_calls);
        }
        _ => {}
    }
}

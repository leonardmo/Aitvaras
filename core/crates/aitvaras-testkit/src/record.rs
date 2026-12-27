//! Recording fixtures from the installed CLIs (docs/TESTING.md,
//! "Re-recording agent fixtures").
//!
//! Recording runs only in the dedicated recording profile: separate CLI
//! homes the maintainer signs into once, with no MCP servers, plugins,
//! skills or instructions. The recorder refuses to run when a home has any
//! of them, so private setup never reaches a recording.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use aitvaras_agents::claude::{self, ClaudeAdapter};
use aitvaras_agents::codex::{self, CodexAdapter};
use aitvaras_agents::launch::{self, LaunchSpec, LaunchToken, ModelAccess, Profile};
use aitvaras_agents::pi::{self, PiAdapter};
use aitvaras_agents::{
    Agent, AgentKind, ProcessTransport, SessionStart, Transport, TransportError,
};
use async_trait::async_trait;
use serde_json::{Value, json};

use crate::fixture::{Entry, Fixture, is_aside};
use crate::sanitize::Sanitizer;
use crate::scenario::{self, Scenario};
use crate::scripted_model::ScriptedModel;

/// The cheapest models (live tests never use bigger ones).
pub const CLAUDE_MODEL: &str = "haiku";
pub const CODEX_MODEL: &str = "gpt-6-luna";

/// Where a Pi for recordings and live tests is. Never the user's own.
pub const PI_BINARY: &str = "AITVARAS_PI_BINARY";

/// Pi's model in recordings, which answers by [`scenario::pi_script`].
pub fn pi_access() -> ModelAccess {
    ModelAccess {
        token: LaunchToken::new("model-token"),
        model: "scripted:1b".into(),
        context_tokens: 32_768,
        images: false,
        tools: true,
        local: true,
    }
}

/// Logs every line in both directions.
#[derive(Debug)]
pub struct Recording {
    inner: Arc<dyn Transport>,
    /// Shared by every process of one scenario (resume and fork restart it).
    pub log: Arc<Mutex<Vec<Entry>>>,
}

impl Recording {
    pub fn new(inner: Arc<dyn Transport>) -> Self {
        Self::with_log(inner, Arc::default())
    }

    pub fn with_log(inner: Arc<dyn Transport>, log: Arc<Mutex<Vec<Entry>>>) -> Self {
        Self { inner, log }
    }

    fn push(&self, entry: Entry) {
        let (Entry::Send(frame) | Entry::Recv(frame)) = &entry;
        if is_aside(frame) {
            return;
        }
        self.log
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(entry);
    }
}

#[async_trait]
impl Transport for Recording {
    async fn send_line(&self, line: &str) -> Result<(), TransportError> {
        if let Ok(frame) = serde_json::from_str(line) {
            self.push(Entry::Send(frame));
        }
        self.inner.send_line(line).await
    }

    async fn recv_line(&self) -> Result<Option<String>, TransportError> {
        let line = self.inner.recv_line().await?;
        if let Some(frame) = line
            .as_deref()
            .and_then(|line| serde_json::from_str::<Value>(line).ok())
        {
            self.push(Entry::Recv(frame));
        }
        Ok(line)
    }

    async fn close(&self) {
        self.inner.close().await;
    }

    async fn exit_code(&self) -> Option<i32> {
        self.inner.exit_code().await
    }
}

/// Why a CLI home is not a clean recording profile, if it isn't.
pub fn check_profile(kind: AgentKind, home: &Path) -> Result<(), String> {
    if !home.is_dir() {
        return Err(format!(
            "{} doesn't exist; sign in to the recording profile first",
            home.display()
        ));
    }
    let present = |name: &str| home.join(name).exists();
    let non_empty_dir = |name: &str| {
        std::fs::read_dir(home.join(name))
            .map(|mut d| d.next().is_some())
            .unwrap_or(false)
    };
    let mut problems = Vec::new();
    match kind {
        AgentKind::Claude => {
            for name in ["CLAUDE.md", "agents", "commands", "output-styles"] {
                if present(name) && (name.ends_with(".md") || non_empty_dir(name)) {
                    problems.push(name.to_owned());
                }
            }
            // `skills/synced` holds the account's Anthropic-provided skills,
            // which the CLI syncs on its own (staging them in `.staging`,
            // moving old ones to `.trash`); skills the user wrote don't
            // belong in a recording profile.
            let own_skills = std::fs::read_dir(home.join("skills"))
                .map(|entries| {
                    entries.flatten().any(|entry| {
                        !["synced", ".staging", ".trash"]
                            .iter()
                            .any(|name| entry.file_name() == *name)
                    })
                })
                .unwrap_or(false);
            if own_skills {
                problems.push("skills".to_owned());
            }
            if present("plugins/installed_plugins.json") {
                problems.push("plugins/installed_plugins.json".to_owned());
            }
            for file in [".claude.json", "settings.json"] {
                let text = std::fs::read_to_string(home.join(file)).unwrap_or_default();
                let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                if value["mcpServers"]
                    .as_object()
                    .is_some_and(|servers| !servers.is_empty())
                {
                    problems.push(format!("{file}: mcpServers"));
                }
                if value["hooks"]
                    .as_object()
                    .is_some_and(|hooks| !hooks.is_empty())
                {
                    problems.push(format!("{file}: hooks"));
                }
                if value["enabledPlugins"]
                    .as_object()
                    .is_some_and(|plugins| !plugins.is_empty())
                {
                    problems.push(format!("{file}: enabledPlugins"));
                }
            }
        }
        // Its folder is new for every launch, so nothing private is in it.
        AgentKind::Pi => {}
        AgentKind::Codex => {
            for name in ["AGENTS.md", "AGENTS.override.md", "prompts"] {
                if present(name) {
                    problems.push(name.to_owned());
                }
            }
            // `skills/.system` holds the skills Codex installs itself.
            let own_skills = std::fs::read_dir(home.join("skills"))
                .map(|entries| {
                    entries
                        .flatten()
                        .any(|entry| entry.file_name() != ".system")
                })
                .unwrap_or(false);
            if own_skills {
                problems.push("skills".into());
            }
            let config = std::fs::read_to_string(home.join("config.toml")).unwrap_or_default();
            for table in ["[mcp_servers", "[plugins", "[hooks", "[projects"] {
                if config.contains(table) {
                    problems.push(format!("config.toml: {table}]"));
                }
            }
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} is not a clean recording profile: {}",
            home.display(),
            problems.join(", ")
        ))
    }
}

/// The recording profile's CLI home for an agent.
pub fn profile_home(kind: AgentKind) -> Option<PathBuf> {
    let root = std::env::var_os("AITVARAS_RECORD_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".aitvaras-record"))
        })?;
    Some(root.join(match kind {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Pi => "pi",
    }))
}

/// Run one scenario against the real CLI and return the sanitized fixture.
pub async fn record(scenario: &Scenario) -> Result<Fixture, String> {
    let home = match scenario.agent {
        // Only sessions, new for every recording.
        AgentKind::Pi => std::env::temp_dir().join(format!("aitvaras-rec-{}", std::process::id())),
        kind => profile_home(kind).ok_or("no HOME")?,
    };
    if scenario.agent == AgentKind::Pi {
        std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    }
    check_profile(scenario.agent, &home)?;
    let project = PathBuf::from(format!(
        "/tmp/aitvaras-rec-{}-{}",
        std::process::id(),
        scenario.name
    ));
    let _ = std::fs::remove_dir_all(&project);
    std::fs::create_dir_all(&project).map_err(|e| e.to_string())?;
    for (path, content) in &scenario.files {
        let file = project.join(path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&file, content).map_err(|e| e.to_string())?;
    }
    let project = project.canonicalize().map_err(|e| e.to_string())?;
    let result = record_in(scenario, &home, &project).await;
    if scenario.agent == AgentKind::Pi {
        let _ = std::fs::remove_dir_all(&home);
    }
    let _ = std::fs::remove_dir_all(&project);
    result
}

async fn record_in(scenario: &Scenario, home: &Path, project: &Path) -> Result<Fixture, String> {
    let parent: Vec<(String, String)> = std::env::vars().collect();
    let profile = Profile {
        name: "recording".into(),
        home: Some(home.to_path_buf()),
        env: Vec::new(),
        mcp: launch::McpReach::default(),
    };
    let path_var = std::env::var("PATH").ok();
    let user_home = std::env::var_os("HOME").map(PathBuf::from);
    let program = match scenario.agent {
        AgentKind::Pi => std::env::var_os(PI_BINARY).map(PathBuf::from),
        kind => launch::locate(kind, path_var.as_deref(), user_home.as_deref(), &|p| {
            p.is_file()
        }),
    }
    .ok_or("the CLI is not installed")?;
    let mut spec = LaunchSpec::new(project, profile.clone());
    spec.policy = scenario.policy;
    spec.model = Some(match scenario.agent {
        AgentKind::Claude => CLAUDE_MODEL.into(),
        AgentKind::Codex => CODEX_MODEL.into(),
        AgentKind::Pi => pi_access().model,
    });
    if scenario.agent == AgentKind::Pi {
        spec.model_access = Some(pi_access());
    }
    // Pi's model while it runs, and what it still has to say.
    let model: Arc<tokio::sync::Mutex<Option<ScriptedModel>>> = Arc::default();
    if scenario.agent == AgentKind::Codex {
        spec.effort = Some("low".into());
    }
    let env = launch::child_env(scenario.agent, &parent, &spec);
    let log: Arc<Mutex<Vec<Entry>>> = Arc::default();
    let launcher = |start: SessionStart| {
        let (spec, program, env, log) =
            (spec.clone(), program.clone(), env.clone(), Arc::clone(&log));
        let kind = scenario.agent;
        let model = Arc::clone(&model);
        Box::pin(async move {
            let args = match kind {
                AgentKind::Claude => claude::arguments(&spec, &start),
                AgentKind::Codex => codex::arguments(&spec),
                AgentKind::Pi => pi::arguments(&spec, &start)?,
            };
            // Recorded inside Aitvaras's sandbox, as every real launch runs
            // (D31): this is the live check that the CLIs work in it.
            let host = aitvaras_agents::sandbox::Host {
                home: std::env::var_os("HOME").map(PathBuf::from),
                deny: Vec::new(),
                read: Vec::new(),
                ..Default::default()
            };
            let process = aitvaras_agents::ProcessSpec {
                program,
                args,
                cwd: spec.cwd.clone(),
                env,
                sandbox: aitvaras_agents::sandbox::for_launch(kind, &spec, &host),
                model: None,
                pi: (kind == AgentKind::Pi)
                    .then(|| pi::Folder::new(&spec))
                    .flatten(),
            };
            let transport = if kind == AgentKind::Pi {
                let mut model = model.lock().await;
                let script = match model.take() {
                    Some(earlier) => earlier.rest(),
                    None => scenario::pi_script(scenario.name),
                };
                let (transport, next) = ScriptedModel::start_pi(&process, script)
                    .await
                    .map_err(|e| e.to_string())?;
                *model = Some(next);
                transport
            } else {
                ProcessTransport::spawn(&process).map_err(|e| e.to_string())?
            };
            let transport = Arc::new(transport);
            let recording = Arc::new(Recording::with_log(transport, log));
            let agent: Box<dyn Agent> = match kind {
                AgentKind::Claude => Box::new(ClaudeAdapter::launched(recording, &spec, None)),
                AgentKind::Codex => Box::new(CodexAdapter::new(recording, spec)),
                AgentKind::Pi => Box::new(PiAdapter::new(recording, spec)),
            };
            agent.start(start).await.map_err(|e| e.to_string())?;
            Ok(agent)
        })
            as std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<Box<dyn Agent>, String>> + Send>,
            >
    };
    let run = scenario::run(&launcher, scenario).await;
    let version = std::process::Command::new(&program)
        .arg("--version")
        .output()
        .ok()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .unwrap_or_default();
    let log = log
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let home_dir = std::env::var("HOME").unwrap_or_default();
    let user = std::env::var("USER").unwrap_or_default();
    let host = std::process::Command::new("hostname")
        .output()
        .ok()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .unwrap_or_default();
    let mut sanitizer = Sanitizer::new(&project.to_string_lossy(), &home_dir, &user, &host);
    if let Some(program) = std::env::var_os(PI_BINARY) {
        sanitizer = sanitizer.with_program(Path::new(&program));
    }
    let entries = sanitizer.entries(&log);
    let meta = json!({
        "cli": meta_name(scenario.agent),
        "version": sanitizer.text(&version),
        "model": spec.model,
        "scenario": scenario.name,
        "source": "recorded",
    });
    let fixture = Fixture { meta, entries };
    if run.failures.is_empty() {
        return Ok(fixture);
    }
    // Keep the sanitized partial recording for diagnosis, outside the
    // fixtures folder.
    let failed =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/record-failed");
    let _ = std::fs::create_dir_all(&failed);
    let path = failed.join(format!(
        "{}-{}.jsonl",
        meta_name(scenario.agent),
        scenario.name
    ));
    let _ = std::fs::write(&path, fixture.to_jsonl());
    Err(format!(
        "{} (partial recording: {})",
        run.failures.join("; "),
        path.display()
    ))
}

/// The agent's name in fixtures and their folder.
pub fn meta_name(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Pi => "pi",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Sink;
    use serde_json::json;

    /// The answer tells of the user's account, and recordings are public.
    #[tokio::test]
    async fn a_recording_leaves_out_the_usage_limits() {
        let sink = Arc::new(Sink::new(|frame| {
            vec![json!({ "type": "control_response",
                "response": { "request_id": frame["request_id"], "response": {} } })]
        }));
        let recording = Recording::new(sink);
        let ask = |id: &str, subtype: &str| {
            json!({ "type": "control_request", "request_id": id,
                "request": { "subtype": subtype } })
        };
        for frame in [ask("aitvaras-usage-1", "get_usage"), ask("1", "initialize")] {
            recording.send_line(&frame.to_string()).await.unwrap();
            assert!(recording.recv_line().await.unwrap().is_some());
        }
        let log = recording.log.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert!(matches!(&log[0], Entry::Send(sent) if sent["request_id"] == "1"));
    }
}

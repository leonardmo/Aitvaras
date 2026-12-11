//! An agent's tool request as a policy call (D14).
//!
//! The CLI asks before it runs a tool its permission policy doesn't allow
//! on its own. Aitvaras turns that request into a `confirmable` call whose
//! "run" is the answer Allow to the CLI: the policy shows the card, applies
//! grants and writes the activity entry, exactly as for its own tools.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use aitvaras_agents::launch::{GATEWAY_SERVER, RUN_OUTSIDE_TOOL};
use aitvaras_agents::{Agent, AgentKind, Answer, RequestId};
use aitvaras_commands::Place;
use aitvaras_model::{
    CommandWarning, Risk, Tool, ToolDefinition, ToolError, ToolOutput, is_memory_call,
};
use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Notify;

/// The agent's name in tool names and provenance (`claude.Bash`).
pub fn agent_name(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
    }
}

/// The agent as the user sees it.
pub fn agent_title(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => "Claude Code",
        AgentKind::Codex => "Codex",
    }
}

/// The definition of an agent's tool. CLIs don't expose their tools'
/// definitions, so the definition (and with it an "Always allow in this
/// project" grant) is the agent plus the tool's name.
pub(crate) fn definition(kind: AgentKind, tool: &str) -> ToolDefinition {
    ToolDefinition {
        name: format!("{}.{tool}", agent_name(kind)),
        title: format!("{tool} ({})", agent_title(kind)),
        description: format!("{tool}, run by {}", agent_title(kind)),
        risk: Risk::Confirmable,
        input_schema: Value::Object(Default::default()),
        annotations: None,
        always_asks: runs_outside(tool),
    }
}

/// Paths reported by native edit tools. Command output and MCP rows
/// don't describe native edits.
pub(crate) fn edited_paths<'a>(kind: AgentKind, tool: &str, input: &'a Value) -> Vec<&'a str> {
    match (kind, tool) {
        (AgentKind::Claude, "Write" | "Edit" | "MultiEdit") => {
            input["file_path"].as_str().into_iter().collect()
        }
        (AgentKind::Claude, "NotebookEdit") => {
            input["notebook_path"].as_str().into_iter().collect()
        }
        (AgentKind::Codex, "edit") => input["changes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|change| change["path"].as_str())
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether `tool` is the gateway's `run_outside_sandbox`.
pub(crate) fn runs_outside(tool: &str) -> bool {
    tool.strip_prefix("mcp__")
        .and_then(|tool| tool.split_once("__"))
        == Some((GATEWAY_SERVER, RUN_OUTSIDE_TOOL))
}

/// Whether a tool runs a shell command, and so can have warnings (D30).
pub(crate) fn is_command(kind: AgentKind, tool: &str) -> bool {
    matches!(
        (kind, tool),
        (AgentKind::Claude, "Bash" | "Monitor") | (AgentKind::Codex, "shell")
    ) || runs_outside(tool)
}

/// The warnings for an agent's tool call (D30) in a chat that works in
/// `folder`. `moved`: its shell may be in another folder by now.
pub(crate) fn command_warnings(
    kind: AgentKind,
    tool: &str,
    input: &Value,
    folder: Option<&Path>,
    moved: bool,
) -> Vec<CommandWarning> {
    if !is_command(kind, tool) {
        return Vec::new();
    }
    let cwd = input["cwd"].as_str().map(PathBuf::from);
    let place = Place {
        // Outside the sandbox, every command gets a new shell.
        moved: moved && cwd.is_none() && !runs_outside(tool),
        cwd,
        ..folder.map(Place::new).unwrap_or_default()
    };
    match &input["command"] {
        Value::String(command) => aitvaras_commands::warnings(command, &place),
        Value::Array(args) => {
            let args: Vec<&str> = args.iter().filter_map(Value::as_str).collect();
            aitvaras_commands::warnings_for_args(&args, &place)
        }
        _ => Vec::new(),
    }
}

/// How much one request of the agent risks (D14). The definition's risk
/// is `confirmable` for every agent tool; this is the one call's:
/// - a command that only reads ([`aitvaras_commands::is_read`]) is a read,
///   which runs in every mode without a card;
/// - a native edit whose files all lie in the chat's folder is a
///   reversible write, as an edit by Aitvaras's own tools is;
/// - anything else, and anything not understood, stays `confirmable`.
///
/// Judged here, before the policy, because the policy decides by risk
/// level alone, never by input text (#104).
pub(crate) fn risk(
    kind: AgentKind,
    tool: &str,
    input: &Value,
    folder: Option<&Path>,
    moved: bool,
) -> Risk {
    if runs_outside(tool) {
        return Risk::Confirmable;
    }
    if is_command(kind, tool) {
        let cwd = input["cwd"].as_str().map(PathBuf::from);
        let place = Place {
            moved: moved && cwd.is_none(),
            cwd,
            ..folder.map(Place::new).unwrap_or_default()
        };
        let read = match &input["command"] {
            Value::String(command) => aitvaras_commands::is_read(command, &place),
            Value::Array(args) => {
                let args: Option<Vec<&str>> = args.iter().map(Value::as_str).collect();
                args.is_some_and(|args| aitvaras_commands::is_read_args(&args, &place))
            }
            _ => false,
        };
        return if read { Risk::Read } else { Risk::Confirmable };
    }
    let mut paths = edited_paths(kind, tool, input);
    // Where Codex renames a file to (`kind.move_path`): it must be inside too.
    if (kind, tool) == (AgentKind::Codex, "edit") {
        for change in input["changes"].as_array().into_iter().flatten() {
            for target in [
                &change["move_path"],
                &change["movePath"],
                &change["kind"]["move_path"],
                &change["kind"]["movePath"],
            ] {
                if let Some(target) = target.as_str() {
                    paths.push(target);
                } else if !target.is_null() {
                    return Risk::Confirmable;
                }
            }
        }
    }
    // Claude Code resolves a relative path against its shell's folder,
    // which isn't known once the shell moved.
    let base = match input["cwd"].as_str() {
        Some(cwd) => Some(Path::new(cwd)),
        None if moved => None,
        None => folder,
    };
    let inside = |path: &&str| {
        let path = Path::new(path);
        let Some(folder) = folder else {
            return false;
        };
        let full = if path.is_absolute() {
            path.to_path_buf()
        } else if let Some(base) = base {
            base.join(path)
        } else {
            return false;
        };
        // No `..` anywhere: what it leads to isn't judged by text.
        !full
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
            && full.starts_with(folder)
    };
    if !paths.is_empty() && paths.iter().all(inside) {
        Risk::ReversibleWrite
    } else {
        Risk::Confirmable
    }
}

/// Whether the agent's shell is elsewhere than `folder` after this call;
/// `None` if the call doesn't move it. Claude Code's Bash keeps its folder
/// from call to call; Codex says where each command runs.
pub(crate) fn moves_shell(
    kind: AgentKind,
    tool: &str,
    input: &Value,
    folder: Option<&Path>,
    moved: bool,
) -> Option<bool> {
    if (kind, tool) != (AgentKind::Claude, "Bash") {
        return None;
    }
    let place = Place {
        moved,
        ..Place::new(folder?)
    };
    let command = input["command"].as_str()?;
    Some(!aitvaras_commands::ends_in_project(command, &place))
}

/// One line for the card and the activity entry: the command or path when
/// the input has one, otherwise the input itself, shortened.
pub fn summarize(tool: &str, input: &Value) -> String {
    if is_memory_call(tool, input) {
        return tool.to_owned();
    }
    const MAX: usize = 200;
    let key = ["command", "cmd", "file_path", "path", "url", "pattern"]
        .iter()
        .find_map(|key| match &input[*key] {
            Value::String(text) => Some(text.clone()),
            Value::Array(parts) => Some(
                parts
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            _ => None,
        });
    let text = key.unwrap_or_else(|| match input {
        Value::Null => String::new(),
        other => other.to_string(),
    });
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = if text.chars().count() > MAX {
        let cut: String = text.chars().take(MAX - 1).collect();
        format!("{cut}…")
    } else {
        text
    };
    if text.is_empty() {
        tool.to_owned()
    } else {
        format!("{tool}: {text}")
    }
}

/// Stop and sending Allow compete for one claim. Cancel still wins if
/// the policy hasn't registered the invocation or created its card yet.
#[derive(Debug, Default)]
pub(crate) struct ApprovalGate {
    claimed: AtomicBool,
    cancelled: Notify,
}

impl ApprovalGate {
    fn claim(&self) -> bool {
        !self.claimed.swap(true, Ordering::AcqRel)
    }

    pub(crate) fn cancel(&self) -> bool {
        if self.claim() {
            self.cancelled.notify_one();
            true
        } else {
            false
        }
    }

    pub(crate) async fn cancelled(&self) {
        self.cancelled.notified().await;
    }
}

/// The call the policy runs for one request: running it answers Allow.
pub(crate) struct AgentApproval {
    definition: ToolDefinition,
    kind: AgentKind,
    agent: Arc<dyn Agent>,
    request: RequestId,
    summary: String,
    warnings: Vec<CommandWarning>,
    gate: Arc<ApprovalGate>,
}

impl AgentApproval {
    pub(crate) fn new(
        kind: AgentKind,
        tool: &str,
        input: &Value,
        warnings: Vec<CommandWarning>,
        agent: Arc<dyn Agent>,
        request: RequestId,
        gate: Arc<ApprovalGate>,
    ) -> Self {
        AgentApproval {
            definition: definition(kind, tool),
            kind,
            agent,
            request,
            summary: summarize(tool, input),
            warnings,
            gate,
        }
    }
}

impl AgentApproval {
    /// The one call's risk level ([`risk`]); `confirmable` until set.
    /// A lower level gets a definition of its own, so "Always allow in
    /// this project" given to an edit in the folder never covers one
    /// outside it (grants are per definition hash, which has no risk).
    pub(crate) fn with_risk(mut self, risk: Risk) -> Self {
        if risk != self.definition.risk {
            let scope = match risk {
                Risk::Read => "reads only",
                Risk::ReversibleWrite => "in the chat's folder",
                Risk::Confirmable => "",
            };
            self.definition.description = format!("{} ({scope})", self.definition.description);
            self.definition.risk = risk;
        }
        self
    }
}

impl fmt::Debug for AgentApproval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentApproval")
            .field("tool", &self.definition.name)
            .field("request", &self.request)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl Tool for AgentApproval {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        self.summary.clone()
    }

    fn warnings(&self, _input: &Value) -> Vec<CommandWarning> {
        self.warnings.clone()
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        if !self.gate.claim() {
            return Err(ToolError::Failed("Approval was stopped.".into()));
        }
        self.agent
            .answer(
                &self.request,
                Answer::Allow {
                    updated_input: None,
                },
            )
            .await
            .map_err(|error| ToolError::Failed(error.to_string()))?;
        Ok(ToolOutput {
            summary: format!("Allowed; {} runs it", agent_title(self.kind)),
            detail: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn summaries_show_the_command_or_path() {
        assert_eq!(
            summarize("Bash", &json!({"command": "ls  -la\n /tmp"})),
            "Bash: ls -la /tmp"
        );
        assert_eq!(
            summarize("commandExecution", &json!({"command": ["git", "status"]})),
            "commandExecution: git status"
        );
        assert_eq!(
            summarize(
                "Write",
                &json!({"file_path": "/home/user/a.md", "content": "x"})
            ),
            "Write: /home/user/a.md"
        );
        assert_eq!(summarize("Thing", &json!(null)), "Thing");
        let long = summarize("Bash", &json!({"command": "x".repeat(500)}));
        assert_eq!(long.chars().count(), "Bash: ".len() + 200);
    }

    #[test]
    fn only_commands_have_warnings() {
        let folder = Some(Path::new("/home/user/project"));
        let rm = json!({"command": "rm a"});
        let deletes = vec![CommandWarning::DeletesFiles];
        let outside = "mcp__aitvaras__run_outside_sandbox";
        for (kind, tool) in [
            (AgentKind::Claude, "Bash"),
            (AgentKind::Claude, outside),
            (AgentKind::Codex, "shell"),
            (AgentKind::Codex, outside),
        ] {
            assert_eq!(
                command_warnings(kind, tool, &rm, folder, false),
                deletes,
                "{tool}"
            );
        }
        assert!(command_warnings(AgentKind::Claude, "Write", &rm, folder, false).is_empty());
        assert!(command_warnings(AgentKind::Claude, "mcp__x__Bash", &rm, folder, false).is_empty());
        // Codex's arguments, and its own folder.
        let args = json!({"command": ["bash", "-lc", "rm a"], "cwd": "/srv"});
        assert_eq!(
            command_warnings(AgentKind::Codex, "shell", &args, folder, false),
            [CommandWarning::DeletesFiles, CommandWarning::OutsideProject]
        );
        for garbage in [
            json!(null),
            json!([]),
            json!({}),
            json!({"command": 5}),
            json!({"command": [1, null], "cwd": {}}),
        ] {
            assert!(command_warnings(AgentKind::Codex, "shell", &garbage, None, false).is_empty());
        }
    }

    #[test]
    fn a_grant_covers_one_agent_tool() {
        assert_eq!(
            definition(AgentKind::Claude, "Bash").hash(),
            definition(AgentKind::Claude, "Bash").hash()
        );
        assert_ne!(
            definition(AgentKind::Claude, "Bash").hash(),
            definition(AgentKind::Codex, "Bash").hash()
        );
    }

    #[test]
    fn known_reads_and_edits_in_the_folder_ask_less() {
        let folder = Some(Path::new("/work/project"));
        let claude =
            |tool: &str, input: Value| risk(AgentKind::Claude, tool, &input, folder, false);
        let codex = |tool: &str, input: Value| risk(AgentKind::Codex, tool, &input, folder, false);
        assert_eq!(claude("Bash", json!({"command": "git status"})), Risk::Read);
        assert_eq!(
            claude("Bash", json!({"command": "rm -rf src"})),
            Risk::Confirmable
        );
        assert_eq!(claude("Bash", json!({"command": 3})), Risk::Confirmable);
        assert_eq!(
            codex(
                "shell",
                json!({"command": ["bash", "-lc", "ls -la"], "cwd": "/work/project"})
            ),
            Risk::Read
        );
        // Git only where its config is protected.
        assert_eq!(
            codex(
                "shell",
                json!({"command": "git status", "cwd": "/work/project/libs/inner"})
            ),
            Risk::Confirmable
        );
        assert_eq!(
            risk(
                AgentKind::Claude,
                "Bash",
                &json!({"command": "git status"}),
                folder,
                true
            ),
            Risk::Confirmable,
            "the shell moved: where git runs isn't known"
        );
        assert_eq!(
            claude("Write", json!({"file_path": "/work/project/src/a.rs"})),
            Risk::ReversibleWrite
        );
        assert_eq!(
            risk(
                AgentKind::Claude,
                "Edit",
                &json!({"file_path": "relative.rs"}),
                folder,
                true
            ),
            Risk::Confirmable,
            "the shell moved: a relative path could be anywhere"
        );
        assert_eq!(
            codex(
                "edit",
                json!({"changes": [{"path": "/work/project/a", "kind": {"type": "update", "move_path": "/etc/a"}}]})
            ),
            Risk::Confirmable,
            "renamed out of the folder"
        );
        assert_eq!(
            codex(
                "edit",
                json!({"changes": [{"path": "/work/project/a", "kind": {"type": "update", "move_path": "/work/project/b"}}]})
            ),
            Risk::ReversibleWrite
        );
        for outside in [
            "/work/other/a.rs",
            "/work/project/../other/a.rs",
            "relative.rs",
        ] {
            let expected = if outside == "relative.rs" {
                Risk::ReversibleWrite
            } else {
                Risk::Confirmable
            };
            assert_eq!(
                claude("Edit", json!({"file_path": outside})),
                expected,
                "{outside}"
            );
        }
        assert_eq!(
            codex(
                "edit",
                json!({"changes": [{"path": "/work/project/a"}, {"path": "/etc/hosts"}]})
            ),
            Risk::Confirmable,
            "one file outside is enough"
        );
        assert_eq!(codex("edit", json!({"changes": []})), Risk::Confirmable);
        assert_eq!(
            claude("WebFetch", json!({"url": "https://example.invalid"})),
            Risk::Confirmable
        );
        assert_eq!(
            claude(
                "mcp__aitvaras__run_outside_sandbox",
                json!({"command": "ls"})
            ),
            Risk::Confirmable
        );
        assert_eq!(
            risk(
                AgentKind::Claude,
                "Write",
                &json!({"file_path": "/work/project/a"}),
                None,
                false
            ),
            Risk::Confirmable,
            "no folder, nothing is inside"
        );
    }

    #[test]
    fn a_grant_for_an_edit_in_the_folder_doesnt_cover_one_outside() {
        let agent = aitvaras_testkit::FakeAgent::new();
        let make = |risk| {
            AgentApproval::new(
                AgentKind::Claude,
                "Edit",
                &Value::Null,
                Vec::new(),
                agent.clone(),
                RequestId("e".into()),
                Arc::new(ApprovalGate::default()),
            )
            .with_risk(risk)
        };
        let inside = make(Risk::ReversibleWrite);
        let outside = make(Risk::Confirmable);
        assert_eq!(inside.definition().name, outside.definition().name);
        assert_ne!(inside.definition().hash(), outside.definition().hash());
        assert_eq!(
            outside.definition().hash(),
            definition(AgentKind::Claude, "Edit").hash(),
            "grants given before keep covering what they covered"
        );
    }

    #[tokio::test]
    async fn a_stop_before_policy_registration_disarms_allow() {
        let agent = aitvaras_testkit::FakeAgent::new();
        let gate = Arc::new(ApprovalGate::default());
        let tool = AgentApproval::new(
            AgentKind::Codex,
            "edit",
            &Value::Null,
            Vec::new(),
            agent.clone(),
            RequestId("edit".into()),
            gate.clone(),
        );
        assert!(gate.cancel());
        tokio::select! {
            biased;
            () = gate.cancelled() => {}
            _ = std::future::ready(()) => panic!("a prior stop must wake the approval task"),
        }
        assert!(tool.run(Value::Null).await.is_err());
        assert!(agent.answers().is_empty());
    }
}

//! An agent's tool request as a policy call (D14).
//!
//! The CLI asks before it runs a tool its permission policy doesn't allow
//! on its own. Aitvaras turns that request into a `confirmable` call whose
//! "run" is the answer Allow to the CLI: the policy shows the card, applies
//! grants and writes the activity entry, exactly as for its own tools.

use std::fmt;
use std::sync::Arc;

use aitvaras_agents::{Agent, AgentKind, Answer, RequestId};
use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use async_trait::async_trait;
use serde_json::Value;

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
        always_asks: false,
    }
}

/// One line for the card and the activity entry: the command or path when
/// the input has one, otherwise the input itself, shortened.
pub fn summarize(tool: &str, input: &Value) -> String {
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

/// The call the policy runs for one request: running it answers Allow.
pub(crate) struct AgentApproval {
    definition: ToolDefinition,
    kind: AgentKind,
    agent: Arc<dyn Agent>,
    request: RequestId,
    summary: String,
}

impl AgentApproval {
    pub(crate) fn new(
        kind: AgentKind,
        tool: &str,
        input: &Value,
        agent: Arc<dyn Agent>,
        request: RequestId,
    ) -> Self {
        AgentApproval {
            definition: definition(kind, tool),
            kind,
            agent,
            request,
            summary: summarize(tool, input),
        }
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

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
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
}

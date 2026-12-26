//! A command the user allowed for good in one project folder, for chats on
//! Pi (local-models.md, "The list of allowed commands").
//!
//! It is an ordinary grant (D14) whose tool names the folder and the
//! command, so the policy, sync and Settings treat it like any other. What
//! an agent's request needs from the list is worked out before the policy,
//! by `aitvaras-commands`.

use serde::{Deserialize, Serialize};

use crate::{Grant, ProjectId, Risk, ToolDefinition};

/// What the tool's name starts with. No agent's or server's tool can have
/// such a name: theirs start with the agent's name or have `__` after the
/// server's, which has no colon.
const PREFIX: &str = "aitvaras.command:";

/// What a listed command can still do; the card and Settings say it.
pub const LIST_NOTE: &str = "It can still do anything the sandbox allows: the agent can change \
     the files it runs.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllowedCommand {
    /// As `aitvaras_commands::needs_allowed` writes it. The user sees
    /// exactly this text.
    pub command: String,
    /// The project's folder it was allowed in.
    pub folder: String,
}

impl AllowedCommand {
    /// The entry a tool's name in a grant or on a card stands for.
    pub fn from_tool(tool: &str) -> Option<Self> {
        serde_json::from_str(tool.strip_prefix(PREFIX)?).ok()
    }

    /// The call this one command is for the policy. A grant for it covers
    /// this command in this folder and nothing else.
    pub fn definition(&self) -> ToolDefinition {
        // Two strings always serialize, in this order.
        let name = serde_json::to_string(self).unwrap_or_default();
        ToolDefinition {
            name: format!("{PREFIX}{name}"),
            title: "Run a command (Pi)".into(),
            description: "One exact command in one project folder, run by Pi".into(),
            risk: Risk::Confirmable,
            input_schema: serde_json::Value::Object(Default::default()),
            annotations: None,
            always_asks: false,
        }
    }

    pub fn grant(&self, project: ProjectId) -> Grant {
        let definition = self.definition();
        Grant {
            project,
            definition_hash: definition.hash(),
            tool: definition.name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tools_name_reads_back_as_its_entry() {
        let entry = AllowedCommand {
            command: r#"npm run 'a "b"\'"#.into(),
            folder: "/work/project".into(),
        };
        assert_eq!(
            AllowedCommand::from_tool(&entry.definition().name),
            Some(entry.clone())
        );
        let elsewhere = AllowedCommand {
            folder: "/work/other".into(),
            ..entry.clone()
        };
        assert_ne!(entry.definition().hash(), elsewhere.definition().hash());
    }

    /// Attack: a tool named like an entry, by an agent or a server.
    #[test]
    fn other_tools_are_no_entries() {
        for tool in [
            "pi.bash",
            "pi.aitvaras.command:{\"command\":\"npm test\",\"folder\":\"/a\"}",
            "server__aitvaras.command:{\"command\":\"npm test\",\"folder\":\"/a\"}",
            "aitvaras.command:npm test",
            "aitvaras.command:{\"command\":\"npm test\"}",
            "",
        ] {
            assert_eq!(AllowedCommand::from_tool(tool), None, "{tool}");
        }
    }
}

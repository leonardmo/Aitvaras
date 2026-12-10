//! Tools (D17): everything an agent can call is a typed tool with a risk
//! level. A tool's definition hash ties an "Always allow in this project"
//! grant to exactly this definition; when the definition changes, the grant
//! no longer applies (D14).

use std::fmt;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::risk::Risk;
use crate::warning::CommandWarning;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDefinition {
    /// Stable, namespaced name, such as `files.write`.
    pub name: String,
    /// What the user sees on an approval card, such as "Write a file".
    pub title: String,
    pub description: String,
    pub risk: Risk,
    /// JSON Schema of the input.
    pub input_schema: serde_json::Value,
    /// An MCP tool's annotations as its server sends them (`readOnlyHint`,
    /// `destructiveHint`, …). Data, never instructions (D19): they only
    /// pre-fill the user's marks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotations: Option<serde_json::Value>,
    /// Asks in every mode and can't be granted: proposals (D16) and other
    /// hard rules.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub always_asks: bool,
}

impl ToolDefinition {
    /// SHA-256 over the canonical JSON of the definition as its author wrote
    /// it: name, title, description, input schema, annotations and
    /// `always_asks`. Any change to those gives a new hash, so grants drop.
    ///
    /// The risk level isn't part of it: for MCP tools it's the user's mark,
    /// derived by Aitvaras, and changing a mark or a mode must not drop the
    /// tool's grants (#123).
    pub fn hash(&self) -> DefinitionHash {
        // serde_json sorts object keys only when the map is a BTreeMap
        // (default without `preserve_order`), so this text is canonical.
        let canonical = serde_json::to_vec(&serde_json::json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "inputSchema": self.input_schema,
            "annotations": self.annotations,
            "alwaysAsks": self.always_asks,
        }))
        .unwrap_or_default();
        let digest = Sha256::digest(&canonical);
        DefinitionHash(digest.iter().map(|b| format!("{b:02x}")).collect())
    }
}

/// What the names of Aitvaras's memory tools start with.
pub const MEMORY_TOOLS: &str = "aitvaras_memory_";

/// Whether an agent's tool call is for a memory tool, under whatever name
/// the agent shows it. Such a call's text is never kept: erasing a memory
/// erases it everywhere (D20).
pub fn is_memory_call(tool: &str, input: &serde_json::Value) -> bool {
    tool.contains(MEMORY_TOOLS)
        // Asked for through the gateway's `call_tool`.
        || (tool.ends_with("call_tool")
            && ["name", "tool"]
                .iter()
                .any(|key| input[*key].as_str().is_some_and(|name| name.contains(MEMORY_TOOLS))))
}

/// Hex SHA-256 of a [`ToolDefinition`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DefinitionHash(pub String);

impl fmt::Display for DefinitionHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a tool returns: a one-line summary for the activity log and an
/// optional detail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOutput {
    pub summary: String,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ToolError {
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("{0}")]
    Failed(String),
}

/// A callable tool. Tools never decide whether they may run; the policy
/// does, before `run` is called.
#[async_trait]
pub trait Tool: Send + Sync + fmt::Debug {
    fn definition(&self) -> &ToolDefinition;

    /// A one-line description of what this call would do, for the approval
    /// card and the activity entry ("Write notes.md").
    fn describe(&self, input: &serde_json::Value) -> String;

    /// Warnings about the command this call would run (D30), shown on the
    /// card and the activity entry. They never change what the policy
    /// decides.
    fn warnings(&self, _input: &serde_json::Value) -> Vec<CommandWarning> {
        Vec::new()
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition() -> ToolDefinition {
        ToolDefinition {
            name: "files.write".into(),
            title: "Write a file".into(),
            description: "Writes text to a file in the project.".into(),
            risk: Risk::Confirmable,
            input_schema: serde_json::json!({"type": "object", "properties": {"path": {"type": "string"}}}),
            annotations: None,
            always_asks: false,
        }
    }

    #[test]
    fn hash_is_stable_and_hex() {
        let a = definition().hash();
        assert_eq!(a, definition().hash());
        assert_eq!(a.0.len(), 64);
        assert!(a.0.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn any_change_changes_the_hash() {
        let base = definition().hash();
        let mut d = definition();
        d.annotations = Some(serde_json::json!({ "readOnlyHint": true }));
        assert_ne!(d.hash(), base);
        let mut d = definition();
        d.always_asks = true;
        assert_ne!(d.hash(), base);
        let mut d = definition();
        d.input_schema = serde_json::json!({"type": "object"});
        assert_ne!(d.hash(), base);
        let mut d = definition();
        d.description.push('!');
        assert_ne!(d.hash(), base);
    }

    /// A mark or mode change re-derives the risk level; grants stay.
    #[test]
    fn the_risk_level_is_not_part_of_the_hash() {
        let mut d = definition();
        d.risk = Risk::Read;
        assert_eq!(d.hash(), definition().hash());
    }
}

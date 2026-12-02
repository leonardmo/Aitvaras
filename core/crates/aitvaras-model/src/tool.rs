//! Tools (D17): everything an agent can call is a typed tool with a risk
//! level. A tool's definition hash ties an "Always allow in this project"
//! grant to exactly this definition; when the definition changes, the grant
//! no longer applies (D14).

use std::fmt;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::risk::Risk;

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
}

impl ToolDefinition {
    /// SHA-256 over the canonical JSON of the whole definition. Any change,
    /// including the risk level or the input schema, gives a new hash.
    pub fn hash(&self) -> DefinitionHash {
        // serde_json sorts object keys only when the map is a BTreeMap
        // (default without `preserve_order`), so this text is canonical.
        let canonical = serde_json::to_vec(&serde_json::json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "risk": self.risk,
            "inputSchema": self.input_schema,
        }))
        .unwrap_or_default();
        let digest = Sha256::digest(&canonical);
        DefinitionHash(digest.iter().map(|b| format!("{b:02x}")).collect())
    }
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
        d.risk = Risk::ReversibleWrite;
        assert_ne!(d.hash(), base);
        let mut d = definition();
        d.input_schema = serde_json::json!({"type": "object"});
        assert_ne!(d.hash(), base);
        let mut d = definition();
        d.description.push('!');
        assert_ne!(d.hash(), base);
    }
}

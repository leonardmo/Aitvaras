//! Fake tools for the skeleton, one per risk level. They touch nothing
//! outside the core: they exist so every path of the policy (runs at once,
//! waits for a card, gets denied, is stopped) can be tried from an app
//! before real tools exist.

use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The demo actions an app can trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum DemoAction {
    /// A `confirmable` call: shows an approval card.
    WriteNote,
    /// A `reversibleWrite` call: runs at once and is logged.
    Tidy,
    /// A `read` call: runs at once and is not logged.
    Look,
}

impl DemoAction {
    pub(crate) fn tool(self) -> &'static str {
        match self {
            DemoAction::WriteNote => WRITE_NOTE,
            DemoAction::Tidy => TIDY,
            DemoAction::Look => LOOK,
        }
    }

    pub(crate) fn input(self, n: u64) -> Value {
        match self {
            DemoAction::WriteNote => {
                json!({ "title": format!("Note {n}"), "text": "Written by the demo." })
            }
            DemoAction::Tidy => json!({ "folder": format!("Inbox {n}") }),
            DemoAction::Look => json!({}),
        }
    }
}

pub(crate) const WRITE_NOTE: &str = "demo.write_note";
pub(crate) const TIDY: &str = "demo.tidy";
pub(crate) const LOOK: &str = "demo.look";

#[derive(Debug)]
pub(crate) struct DemoTool {
    definition: ToolDefinition,
}

impl DemoTool {
    pub(crate) fn all() -> Vec<DemoTool> {
        let make = |name: &str, title: &str, description: &str, risk| DemoTool {
            definition: ToolDefinition {
                name: name.to_owned(),
                title: title.to_owned(),
                description: description.to_owned(),
                risk,
                input_schema: json!({ "type": "object" }),
                annotations: None,
                always_asks: false,
            },
        };
        vec![
            make(
                WRITE_NOTE,
                "Write a note",
                "Demo: pretends to write a note. Asks first.",
                Risk::Confirmable,
            ),
            make(
                TIDY,
                "Tidy a folder",
                "Demo: pretends to tidy a folder. Runs at once, logged.",
                Risk::ReversibleWrite,
            ),
            make(
                LOOK,
                "Look around",
                "Demo: reads nothing. Runs at once.",
                Risk::Read,
            ),
        ]
    }
}

fn text(input: &Value, key: &str) -> Result<String, ToolError> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| ToolError::InvalidInput(format!("missing \"{key}\"")))
}

#[async_trait]
impl Tool for DemoTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &Value) -> String {
        match self.definition.name.as_str() {
            WRITE_NOTE => format!(
                "Write the note “{}”",
                text(input, "title").unwrap_or_else(|_| "untitled".into())
            ),
            TIDY => format!(
                "Tidy “{}”",
                text(input, "folder").unwrap_or_else(|_| "a folder".into())
            ),
            _ => "Look around".to_owned(),
        }
    }

    async fn run(&self, input: Value) -> Result<ToolOutput, ToolError> {
        match self.definition.name.as_str() {
            WRITE_NOTE => {
                let title = text(&input, "title")?;
                Ok(ToolOutput {
                    summary: format!("Wrote “{title}” (demo, nothing was saved)."),
                    detail: text(&input, "text").ok(),
                })
            }
            TIDY => Ok(ToolOutput {
                summary: format!("Tidied “{}” (demo).", text(&input, "folder")?),
                detail: None,
            }),
            _ => Ok(ToolOutput {
                summary: "Nothing to see (demo).".to_owned(),
                detail: None,
            }),
        }
    }
}

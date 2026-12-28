//! The step list of the launch's agent (`aitvaras_agents::steps`). A call
//! only gets checked and answered here: the agent's adapter shows it.

use std::sync::Arc;

use aitvaras_agents::steps::{self, MOST_STEPS};
use rmcp::model::{CallToolResult, ContentBlock, MetaObject, Tool as McpTool, ToolAnnotations};
use serde_json::{Map, Value, json};

pub use aitvaras_agents::launch::SET_STEPS_TOOL as SET_STEPS;

pub(crate) fn exposed() -> McpTool {
    let schema = json!({
        "type": "object",
        "required": ["steps"],
        "properties": {
            "steps": {
                "type": "array",
                "minItems": 1,
                "maxItems": MOST_STEPS,
                "items": {
                    "type": "object",
                    "required": ["text", "status"],
                    "properties": {
                        "text": { "type": "string", "description": "What the step does, in a few plain words" },
                        "status": { "type": "string", "enum": ["pending", "in_progress", "done"] }
                    }
                }
            }
        }
    });
    let mut tool = McpTool::default();
    tool.name = SET_STEPS.into();
    tool.description = Some(
        "Shows the user the steps of your task and how far you are. Each call sends the whole \
         list, in order, and replaces the last one. Not for subagents."
            .into(),
    );
    tool.input_schema = Arc::new(schema.as_object().cloned().unwrap_or_default());
    // It changes nothing: a CLI that plans may call it too.
    let mut hints = ToolAnnotations::new();
    hints.read_only_hint = Some(true);
    hints.open_world_hint = Some(false);
    tool.annotations = Some(hints);
    // Claude Code shows other servers' tools only once it searches for them,
    // and nobody searches for this one.
    let mut meta = MetaObject::new();
    meta.insert("anthropic/alwaysLoad".into(), Value::Bool(true));
    tool.meta = Some(meta);
    tool
}

pub(crate) fn answer(arguments: Option<Map<String, Value>>) -> CallToolResult {
    match steps::read(&Value::Object(arguments.unwrap_or_default())) {
        Ok(_) => CallToolResult::success(vec![ContentBlock::text("Shown.")]),
        Err(why) => CallToolResult::error(vec![ContentBlock::text(why)]),
    }
}

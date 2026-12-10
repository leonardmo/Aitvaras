//! Aitvaras's own tools behind the gateway.
//!
//! To add one: implement [`aitvaras_model::Tool`] for a call, implement
//! [`AitvarasTool`] to make it for a launch, and add it with
//! [`crate::Gateway::add_tool`]. The gateway lists it and runs every call
//! through the policy at the tool's risk level (D14), with the launch's
//! chat, project and mode.

use std::sync::Arc;

use aitvaras_model::{Risk, Tool, ToolDefinition};
use rmcp::model::{Tool as McpTool, ToolAnnotations};

use crate::launch::LaunchContext;

/// One of Aitvaras's own tools. Its definition's name is the name agents
/// see: `aitvaras_<what>`, without `__`, which marks a server's tool.
pub trait AitvarasTool: Send + Sync {
    /// The tool bound to this launch (its chat, project and folder), or
    /// `None` where it isn't offered. Asked for every listing and call, so
    /// it must be quick. What a successful run returns as its summary is
    /// the agent's answer.
    fn for_launch(&self, launch: &LaunchContext) -> Option<Arc<dyn Tool>>;
}

/// The tool as the agent sees it.
pub(crate) fn exposed(definition: &ToolDefinition) -> McpTool {
    let mut tool = McpTool::default();
    tool.name = definition.name.clone().into();
    tool.description = Some(definition.description.clone().into());
    tool.input_schema = Arc::new(
        definition
            .input_schema
            .as_object()
            .cloned()
            .unwrap_or_default(),
    );
    let mut hints = ToolAnnotations::new();
    hints.read_only_hint = Some(definition.risk == Risk::Read);
    hints.destructive_hint = Some(definition.risk == Risk::Confirmable);
    tool.annotations = Some(hints);
    tool
}

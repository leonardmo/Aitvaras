//! `aitvaras_devices`: where the agent runs and what the user's other
//! devices offer (agents.md, "Where the agent runs"). A read: it changes
//! nothing and names no address, port or key.

use std::sync::Arc;

use rmcp::model::{CallToolResult, ContentBlock, Tool as McpTool, ToolAnnotations};
use serde::Serialize;
use serde_json::json;

/// The tool's name as the agent sees it (`mcp__aitvaras__aitvaras_devices`).
pub const DEVICES_TOOL: &str = "aitvaras_devices";

/// One device as the tool reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub name: String,
    /// The device the agent runs on.
    pub this_device: bool,
    pub online: bool,
    /// Such as "macOS" or "Linux", when the device said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    /// What the device can do for chats, such as "chats" or "files".
    pub capabilities: Vec<String>,
    pub models: Vec<ModelInfo>,
}

/// An agent or model a device can run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub name: String,
    /// Runs on a provider's servers, not on the device.
    pub cloud: bool,
}

/// Where the gateway gets the devices from: the core of the peer it runs on.
pub trait DeviceDirectory: Send + Sync {
    fn devices(&self) -> Vec<DeviceInfo>;
    /// Local-only mode (D4): only local models are listed.
    fn local_only(&self) -> bool;
}

pub(crate) fn exposed() -> McpTool {
    let mut tool = McpTool::default();
    tool.name = DEVICES_TOOL.into();
    tool.description = Some(
        "Lists the user's devices: which one you run on, which are online, what each can do \
         and which agents and models it runs."
            .into(),
    );
    tool.input_schema = Arc::new(
        json!({"type": "object", "properties": {}})
            .as_object()
            .cloned()
            .unwrap_or_default(),
    );
    let mut read_only = ToolAnnotations::new();
    read_only.read_only_hint = Some(true);
    tool.annotations = Some(read_only);
    tool
}

pub(crate) fn call(directory: &dyn DeviceDirectory) -> CallToolResult {
    let local_only = directory.local_only();
    let devices: Vec<DeviceInfo> = directory
        .devices()
        .into_iter()
        .map(|mut device| {
            if local_only {
                device.models.retain(|model| !model.cloud);
            }
            device
        })
        .collect();
    let text = serde_json::to_string_pretty(&json!({ "devices": devices }))
        .unwrap_or_else(|_| "{\"devices\": []}".to_owned());
    CallToolResult::success(vec![ContentBlock::text(text)])
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    struct Fixed(bool);

    impl DeviceDirectory for Fixed {
        fn devices(&self) -> Vec<DeviceInfo> {
            vec![DeviceInfo {
                name: "Server".into(),
                this_device: true,
                online: true,
                os: Some("Linux".into()),
                capabilities: vec!["chats".into()],
                models: vec![
                    ModelInfo {
                        name: "Claude Code".into(),
                        cloud: true,
                    },
                    ModelInfo {
                        name: "local-model".into(),
                        cloud: false,
                    },
                ],
            }]
        }
        fn local_only(&self) -> bool {
            self.0
        }
    }

    fn text(result: &CallToolResult) -> String {
        serde_json::to_string(&result.content).unwrap()
    }

    #[test]
    fn local_only_mode_lists_only_local_models() {
        let all = text(&call(&Fixed(false)));
        assert!(all.contains("Claude Code") && all.contains("local-model"));
        let local = text(&call(&Fixed(true)));
        assert!(!local.contains("Claude Code") && local.contains("local-model"));
    }
}

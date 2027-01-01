//! `aitvaras_devices`: where the agent runs and what the user's other
//! devices offer (agents.md, "Where the agent runs"). A read: it changes
//! nothing and names no address, port or key.

use std::fmt;
use std::sync::Arc;

use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use async_trait::async_trait;
use serde::Serialize;
use serde_json::{Value, json};

use crate::launch::LaunchContext;
use crate::own::AitvarasTool;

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

/// The tool, for [`crate::Gateway::add_tool`].
pub struct DevicesTool(Arc<Devices>);

impl DevicesTool {
    pub fn new(directory: Arc<dyn DeviceDirectory>) -> Self {
        Self(Arc::new(Devices {
            definition: ToolDefinition {
                name: DEVICES_TOOL.into(),
                title: "List devices".into(),
                description: "Lists the user's devices: which one you run on, which are online, \
                              what each can do and which agents and models it runs."
                    .into(),
                risk: Risk::Read,
                input_schema: json!({"type": "object", "properties": {}}),
                annotations: None,
                always_asks: false,
            },
            directory,
        }))
    }
}

impl fmt::Debug for DevicesTool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DevicesTool")
    }
}

impl AitvarasTool for DevicesTool {
    fn for_launch(&self, _launch: &LaunchContext) -> Option<Arc<dyn Tool>> {
        Some(self.0.clone())
    }
}

struct Devices {
    definition: ToolDefinition,
    directory: Arc<dyn DeviceDirectory>,
}

impl fmt::Debug for Devices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Devices")
    }
}

#[async_trait]
impl Tool for Devices {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        self.definition.title.clone()
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        // It looks on the disk for what is installed.
        let directory = self.directory.clone();
        let summary = tokio::task::spawn_blocking(move || listing(directory.as_ref()))
            .await
            .map_err(|_| ToolError::Failed("The devices couldn't be listed.".into()))?;
        Ok(ToolOutput {
            summary,
            detail: None,
        })
    }
}

fn listing(directory: &dyn DeviceDirectory) -> String {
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
    serde_json::to_string_pretty(&json!({ "devices": devices }))
        .unwrap_or_else(|_| "{\"devices\": []}".to_owned())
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

    #[test]
    fn local_only_mode_lists_only_local_models() {
        let all = listing(&Fixed(false));
        assert!(all.contains("Claude Code") && all.contains("local-model"));
        let local = listing(&Fixed(true));
        assert!(!local.contains("Claude Code") && local.contains("local-model"));
    }
}

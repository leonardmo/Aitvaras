//! A project's package caches (D31): how large they are, and "Clear".

use std::path::PathBuf;
use std::sync::Arc;

use aitvaras_contain::Caught;
use aitvaras_model::{ProjectId, Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::Value;

use crate::core::{RemoteDevice, unexpected};
use crate::error::CoreError;
use crate::remote::wire::{Action, Reply};

pub(crate) const CLEAR_CACHES_TOOL: &str = "project.clear_caches";

/// Deletes what builds in one project downloaded. All of it can be
/// downloaded again.
#[derive(Debug)]
pub(crate) struct ClearCachesTool {
    root: PathBuf,
    definition: ToolDefinition,
}

#[derive(Deserialize)]
struct ClearInput {
    project: ProjectId,
}

impl ClearCachesTool {
    pub(crate) fn new(root: PathBuf) -> Arc<Self> {
        Arc::new(ClearCachesTool {
            root,
            definition: ToolDefinition {
                name: CLEAR_CACHES_TOOL.to_owned(),
                title: "Clear a project's build caches".to_owned(),
                description: "Deletes the packages builds in one project downloaded.".to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": {"project": {"type": "string"}},
                    "required": ["project"]
                }),
                annotations: None,
                always_asks: false,
            },
        })
    }
}

#[async_trait]
impl Tool for ClearCachesTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _: &Value) -> String {
        "Clear this project's build caches".to_owned()
    }

    async fn run(&self, input: Value) -> Result<ToolOutput, ToolError> {
        let ClearInput { project } =
            serde_json::from_value(input).map_err(|e| ToolError::InvalidInput(e.to_string()))?;
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || aitvaras_chat::caches::clear(&root, project))
            .await
            .map_err(|e| ToolError::Failed(Caught::from(e).to_string()))?
            .map_err(|e| ToolError::Failed(format!("The build caches can't be deleted: {e}")))?;
        Ok(ToolOutput {
            summary: "Cleared the build caches".into(),
            detail: None,
        })
    }
}

impl RemoteDevice {
    /// [`crate::Core::project_cache_size`] on that device.
    pub async fn project_cache_size(&self, project: &str) -> Result<u64, CoreError> {
        let project = project.to_owned();
        match self.act(Action::ProjectCacheSize { project }).await? {
            Reply::CacheSize { bytes } => Ok(bytes),
            _ => Err(unexpected()),
        }
    }

    /// [`crate::Core::clear_project_caches`] on that device.
    pub async fn clear_project_caches(&self, project: &str) -> Result<(), CoreError> {
        let project = project.to_owned();
        self.done(Action::ClearProjectCaches { project }).await
    }
}

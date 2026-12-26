//! Settings → Permissions (#232, #123): what the user always allowed, per
//! project, each with Remove. Removing passes the policy like any change,
//! so it is in the activity log; it syncs, so every device stops using it.

use aitvaras_contain::Caught;
use std::sync::Arc;

use aitvaras_model::{Grant, Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_store::ops::{self, grant_entity};
use aitvaras_store::{Change, Store, StoreError};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::diff::{Edit, keyed_diff};
use crate::subscription::Screen;

/// The tool a removal passes (D14).
pub const REMOVE_GRANT_TOOL: &str = "permissions.remove";

/// One "Always allow" grant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct GrantRow {
    /// Pass it to Remove.
    pub id: String,
    pub project_id: String,
    pub project_name: String,
    /// The tool as agents call it (`claude.Bash`, `notes.create`).
    pub tool: String,
}

/// The rows, by project name, then tool. Grants of deleted projects don't
/// count and aren't shown.
pub(crate) fn load(store: &Store) -> Result<Vec<GrantRow>, StoreError> {
    store.read(|conn| {
        let projects = ops::list_projects(conn)?;
        let grants = ops::active_grants(conn)?;
        let mut rows = Vec::new();
        // list_projects is sorted by name; grants come by project, then tool.
        for project in &projects {
            for grant in grants.iter().filter(|grant| grant.project == project.id) {
                rows.push(GrantRow {
                    id: grant_entity(grant).to_string(),
                    project_id: project.id.to_string(),
                    project_name: project.name.clone(),
                    tool: if grant.tool == aitvaras_model::conversation::SEND {
                        "Conversations across this project, including future chats".into()
                    } else if let Some(pair) = grant.tool.strip_prefix("aitvaras_message_chat/") {
                        format!("Conversation: {}", pair.replace('/', " ↔ "))
                    } else if let hosts = aitvaras_tools::network::hosts_in(&grant.tool)
                        && !hosts.is_empty()
                    {
                        format!("Network access for every command: {}", hosts.join(", "))
                    } else {
                        grant.tool.clone()
                    },
                });
            }
        }
        Ok(rows)
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PermissionsPatch {
    Reset { rows: Vec<GrantRow> },
    Insert { index: u32, row: GrantRow },
    Remove { index: u32 },
    Update { index: u32, row: GrantRow },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait PermissionsListener: Send + Sync {
    fn on_patches(&self, patches: Vec<PermissionsPatch>);
}

pub(crate) struct PermissionsScreen {
    pub(crate) listener: Arc<dyn PermissionsListener>,
}

impl Screen for PermissionsScreen {
    type Request = ();
    type State = Vec<GrantRow>;
    type Patch = PermissionsPatch;

    fn cares(&self, change: Change) -> bool {
        matches!(change, Change::Grants | Change::Projects)
    }

    fn update(
        &mut self,
        store: &Store,
        _request: &(),
        previous: Option<&Vec<GrantRow>>,
        _changes: &[Change],
    ) -> Result<(Vec<GrantRow>, Vec<PermissionsPatch>), StoreError> {
        let rows = load(store)?;
        let patches = match previous {
            None => vec![PermissionsPatch::Reset { rows: rows.clone() }],
            Some(previous) => keyed_diff(previous, &rows, |row| row.id.clone())
                .into_iter()
                .map(|edit| match edit {
                    Edit::Insert { index, item } => PermissionsPatch::Insert {
                        index: index as u32,
                        row: item,
                    },
                    Edit::Remove { index } => PermissionsPatch::Remove {
                        index: index as u32,
                    },
                    Edit::Update { index, item } => PermissionsPatch::Update {
                        index: index as u32,
                        row: item,
                    },
                })
                .collect(),
        };
        Ok((rows, patches))
    }

    fn deliver(&self, patches: Vec<PermissionsPatch>) {
        self.listener.on_patches(patches);
    }
}

/// `permissions.remove`: turns one "Always allow" grant off. The tool then
/// asks again in that project.
#[derive(Debug)]
pub struct RemoveGrantTool {
    store: Store,
    definition: ToolDefinition,
}

impl RemoveGrantTool {
    pub fn new(store: Store) -> Arc<Self> {
        Arc::new(RemoveGrantTool {
            store,
            definition: ToolDefinition {
                name: REMOVE_GRANT_TOOL.to_owned(),
                title: "Remove an Always allow".to_owned(),
                description: "Turns off one grant, so the tool asks again in that project."
                    .to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "grant": {"type": "string"},
                        "tool": {"type": "string"}
                    },
                    "required": ["grant"]
                }),
                annotations: None,
                always_asks: false,
            },
        })
    }

    fn find(&self, id: &str) -> Result<Grant, ToolError> {
        find_grant(&self.store, id)
            .map_err(|e| ToolError::Failed(e.to_string()))?
            .ok_or_else(|| ToolError::Failed("There's no such permission.".into()))
    }
}

/// The active grant whose row `id` this is. Blocking: a store read.
pub(crate) fn find_grant(store: &Store, id: &str) -> Result<Option<Grant>, StoreError> {
    Ok(store
        .read(ops::active_grants)?
        .into_iter()
        .find(|grant| grant_entity(grant).to_string() == id))
}

#[derive(Deserialize)]
struct RemoveInput {
    grant: String,
}

#[async_trait]
impl Tool for RemoveGrantTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    /// `tool` is only for the log; what is removed is `grant`'s own tool.
    fn describe(&self, input: &Value) -> String {
        match input.get("tool").and_then(Value::as_str) {
            Some(tool) => format!("Stop always allowing {tool}"),
            None => "Remove an Always allow".to_owned(),
        }
    }

    async fn run(&self, input: Value) -> Result<ToolOutput, ToolError> {
        let input: RemoveInput =
            serde_json::from_value(input).map_err(|e| ToolError::InvalidInput(e.to_string()))?;
        let store = self.store.clone();
        let id = input.grant;
        let grant = {
            let tool = RemoveGrantTool {
                store: store.clone(),
                definition: self.definition.clone(),
            };
            tokio::task::spawn_blocking(move || tool.find(&id))
                .await
                .map_err(|e| ToolError::Failed(Caught::from(e).to_string()))??
        };
        let summary = format!("Stopped always allowing {}", grant.tool);
        store
            .write(move |ctx| ctx.set_grant(&grant, false))
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        Ok(ToolOutput {
            summary,
            detail: None,
        })
    }
}

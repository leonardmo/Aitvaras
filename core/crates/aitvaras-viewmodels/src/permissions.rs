//! Settings → Permissions (#232, #123): what the user always allowed, per
//! project, each with Remove. Removing passes the policy like any change,
//! so it is in the activity log; it syncs, so every device stops using it.

use aitvaras_contain::Caught;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aitvaras_model::{
    AllowedCommand, Grant, ProjectId, Risk, ServerGrant, Tool, ToolDefinition, ToolError,
    ToolOutput,
};
use aitvaras_store::ops::{self, grant_entity};
use aitvaras_store::{Change, Store, StoreError, chats};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::core::RemoteDevice;
use crate::diff::{Edit, keyed_diff};
use crate::error::CoreError;
use crate::remote::wire::Action;
use crate::subscription::Screen;

/// The tool a removal passes (D14).
pub const REMOVE_GRANT_TOOL: &str = "permissions.remove";
/// The tool a command the user adds in Settings passes (D14).
pub const ALLOW_COMMAND_TOOL: &str = "permissions.allow_command";

/// One "Always allow" grant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct GrantRow {
    /// Pass it to Remove.
    pub id: String,
    pub project_id: String,
    pub project_name: String,
    /// The tool as agents call it (`claude.Bash`, `notes.create`), or the
    /// one command allowed, exactly as it is stored.
    pub tool: String,
    /// For one command (#543): the project folder it is allowed in, for
    /// chats on Pi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub folder: Option<String>,
}

/// A grant's tool as the user knows it: the command itself for an entry of
/// the list.
pub(crate) fn name(tool: &str) -> String {
    if let Some(server) = ServerGrant::from_tool(tool) {
        return server.words();
    }
    AllowedCommand::from_tool(tool).map_or_else(|| tool.to_owned(), |entry| entry.command)
}

/// The rows, by project name, then tool. Grants of deleted projects don't
/// count and aren't shown.
pub(crate) fn load(store: &Store) -> Result<Vec<GrantRow>, StoreError> {
    let me = store.device_hex();
    store.read(|conn| {
        let projects = ops::list_projects(conn)?;
        let grants = ops::active_grants(conn)?;
        let mut rows = Vec::new();
        // list_projects is sorted by name; grants come by project, then tool.
        for project in &projects {
            for grant in grants.iter().filter(|grant| grant.project == project.id) {
                let command = AllowedCommand::from_tool(&grant.tool);
                rows.push(GrantRow {
                    id: grant_entity(grant).to_string(),
                    project_id: project.id.to_string(),
                    project_name: project.name.clone(),
                    folder: command.as_ref().map(|entry| entry.folder.clone()),
                    tool: if let Some(entry) = command {
                        entry.command
                    } else if let Some(server) = ServerGrant::from_grant(grant) {
                        if server.device() == me {
                            server.words()
                        } else {
                            format!("{}, on another device", server.words())
                        }
                    } else if grant.tool == aitvaras_model::conversation::SEND {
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
        let summary = format!("Stopped always allowing {}", name(&grant.tool));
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

/// `command` as an entry of the project's list, for the project's folder on
/// this device. General without one of its own works in `workspace`, as its
/// chats do. The error says what is wrong with the command.
pub(crate) async fn entry(
    store: &Store,
    workspace: &Path,
    project: ProjectId,
    command: &str,
) -> Result<AllowedCommand, ToolError> {
    let (store, command) = (store.clone(), command.to_owned());
    let general = aitvaras_chat::general_folder(workspace);
    tokio::task::spawn_blocking(move || {
        let folder = store
            .read(|conn| chats::folder(conn, project))
            .map_err(|e| ToolError::Failed(e.to_string()))?
            .map(PathBuf::from);
        let folder = match folder {
            None if project == ProjectId::GENERAL => {
                std::fs::create_dir_all(&general).map_err(|e| {
                    ToolError::Failed(format!("Can't create General's folder: {e}"))
                })?;
                Some(general)
            }
            folder => folder,
        };
        let folder = folder
            .and_then(|folder| aitvaras_sandbox::real_path(&folder))
            .ok_or_else(|| {
                ToolError::InvalidInput("This project has no folder on this device.".into())
            })?;
        let command = aitvaras_commands::list_entry(&command, &folder).ok_or_else(|| {
            ToolError::InvalidInput(
                "Only one plain command can be allowed, such as npm test: no pipes, redirects, \
                 variables or globs, and nothing with a warning. Commands that only read run \
                 without asking."
                    .into(),
            )
        })?;
        Ok(AllowedCommand {
            command,
            folder: folder.to_string_lossy().into_owned(),
        })
    })
    .await
    .map_err(|e| ToolError::Failed(Caught::from(e).to_string()))?
}

/// `permissions.allow_command`: puts one command on a project's list, as
/// the user typed it in Settings. No agent has this tool; one can only
/// propose the change (D16).
#[derive(Debug)]
pub struct AllowCommandTool {
    store: Store,
    workspace: PathBuf,
    definition: ToolDefinition,
}

impl AllowCommandTool {
    pub fn new(store: Store, workspace: PathBuf) -> Arc<Self> {
        Arc::new(AllowCommandTool {
            store,
            workspace,
            definition: ToolDefinition {
                name: ALLOW_COMMAND_TOOL.to_owned(),
                title: "Always allow a command".to_owned(),
                description: "Lets chats on Pi run one exact command in the project's folder."
                    .to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "project": {"type": "string"},
                        "command": {"type": "string"}
                    },
                    "required": ["project", "command"]
                }),
                annotations: None,
                always_asks: false,
            },
        })
    }
}

#[derive(Deserialize)]
struct AllowInput {
    project: ProjectId,
    command: String,
}

#[async_trait]
impl Tool for AllowCommandTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &Value) -> String {
        let command = input["command"].as_str().unwrap_or_default();
        format!("Always allow {command}")
    }

    async fn run(&self, input: Value) -> Result<ToolOutput, ToolError> {
        let input: AllowInput =
            serde_json::from_value(input).map_err(|e| ToolError::InvalidInput(e.to_string()))?;
        let entry = entry(&self.store, &self.workspace, input.project, &input.command).await?;
        let summary = format!("Always allowing {}", entry.command);
        let grant = entry.grant(input.project);
        self.store
            .write(move |ctx| ctx.set_grant(&grant, true))
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        Ok(ToolOutput {
            summary,
            detail: None,
        })
    }
}

impl RemoteDevice {
    /// [`crate::Core::allow_command`], for the project's folder there.
    pub async fn allow_command(&self, project: &str, command: &str) -> Result<(), CoreError> {
        self.done(Action::AllowCommand {
            project: project.to_owned(),
            command: command.to_owned(),
        })
        .await
    }
}

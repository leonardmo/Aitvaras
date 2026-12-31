//! Settings → MCP servers (#123): one row per server Aitvaras runs behind
//! its gateway, sorted by name, with where it's on and the user's tool
//! marks. Secret values never reach this screen; it only says which
//! settings are secret.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use aitvaras_model::{McpServerDefinition, McpTransport, Risk, SettingValue, StoredMark};
use aitvaras_policy::marks::current_mark;
use aitvaras_store::mcp::{self, McpServerRecord};
use aitvaras_store::{Change, Store, StoreError, ops};
use serde::{Deserialize, Serialize};

use crate::diff::{Edit, keyed_diff};
use crate::subscription::Screen;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum McpServerKind {
    /// A command the gateway starts on this device.
    Stdio,
    /// A URL the gateway calls.
    Http,
}

/// A tool's mark, as the settings screen offers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ToolMarkKind {
    /// Runs in every mode.
    Read,
    /// Asks in Ask; runs in Auto and Full access.
    Change,
    /// Asks in Ask and Auto; runs in Full access.
    Critical,
}

impl From<ToolMarkKind> for Risk {
    fn from(mark: ToolMarkKind) -> Self {
        match mark {
            ToolMarkKind::Read => Risk::Read,
            ToolMarkKind::Change => Risk::ReversibleWrite,
            ToolMarkKind::Critical => Risk::Confirmable,
        }
    }
}

impl From<Risk> for ToolMarkKind {
    fn from(risk: Risk) -> Self {
        match risk {
            Risk::Read => ToolMarkKind::Read,
            Risk::ReversibleWrite => ToolMarkKind::Change,
            Risk::Confirmable => ToolMarkKind::Critical,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ToolMarkView {
    pub tool: String,
    pub mark: ToolMarkKind,
}

/// One tool on a server's page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct McpToolRow {
    pub tool: String,
    /// What applies now.
    pub mark: ToolMarkKind,
    /// The server changed the tool since the user marked it.
    pub changed: bool,
    /// Which version of the tool this is. A new mark counts for it only.
    pub definition: String,
}

/// The tools a server just listed, sorted by name, with what applies to
/// each: the same as for a call (`Gateway`).
pub(crate) fn listed_tools(
    server: &McpServerRecord,
    listed: Vec<(String, StoredMark)>,
    marks: &BTreeMap<String, StoredMark>,
) -> Vec<McpToolRow> {
    let mut rows: Vec<_> = listed
        .into_iter()
        .map(|(tool, starting)| {
            let stored = marks.get(&tool);
            let hash = starting.definition_hash;
            let known = stored.is_some_and(|mark| mark.definition_hash == hash);
            let mark = if server.reviewed_definition && !known {
                Risk::Confirmable
            } else {
                current_mark(starting.risk, &hash, stored)
            };
            McpToolRow {
                mark: mark.into(),
                changed: stored.is_some() && !known,
                definition: hash.0,
                tool,
            }
        })
        .collect();
    rows.sort_by(|a, b| a.tool.cmp(&b.tool));
    rows
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct McpProjectSwitch {
    pub project_id: String,
    pub project_name: String,
    pub on: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct McpServerRow {
    pub id: String,
    pub name: String,
    pub kind: McpServerKind,
    /// What runs, shown prominently: the URL, or the exact command and
    /// arguments.
    pub target: String,
    /// Plain HTTP on this device or the home network.
    pub unencrypted: bool,
    pub runs_locally_only: bool,
    /// Only the device that shows it has it; no other one knows it.
    pub only_here: bool,
    /// On in projects that don't switch it off.
    pub all_projects: bool,
    /// Every live project with whether the server is on there.
    pub projects: Vec<McpProjectSwitch>,
    /// Names of the settings (environment variables or headers) kept in
    /// the secret store.
    pub secret_settings: Vec<String>,
    /// The tools the user marked, by name. Those without a mark use the one
    /// their annotations give; only a device that connects knows them.
    pub marks: Vec<McpToolRow>,
}

impl McpServerRow {
    fn new(
        server: &McpServerRecord,
        projects: Vec<McpProjectSwitch>,
        marks: Vec<McpToolRow>,
    ) -> Self {
        let definition = &server.definition;
        let (kind, target, settings) = match &definition.transport {
            McpTransport::Stdio { command, args, env } => (
                McpServerKind::Stdio,
                std::iter::once(command.as_str())
                    .chain(args.iter().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join(" "),
                env,
            ),
            McpTransport::Http { url, headers } => (McpServerKind::Http, url.clone(), headers),
        };
        McpServerRow {
            id: server.id.to_string(),
            name: definition.name.clone(),
            kind,
            target,
            unencrypted: definition.is_unencrypted(),
            runs_locally_only: definition.runs_locally_only,
            only_here: server.runs_on_device.is_some(),
            all_projects: server.all_projects,
            projects,
            secret_settings: settings
                .iter()
                .filter(|s| s.value == SettingValue::Secret)
                .map(|s| s.name.clone())
                .collect(),
            marks,
        }
    }
}

/// What the user enters to add a server. Secret settings carry no value
/// here; the app puts it into the secret store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct McpServerInput {
    pub name: String,
    pub kind: McpServerKind,
    /// The URL (HTTP) or the command (stdio).
    pub target: String,
    /// Stdio only.
    pub args: Vec<String>,
    pub settings: Vec<McpSettingInput>,
    pub runs_locally_only: bool,
    pub all_projects: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct McpSettingInput {
    pub name: String,
    /// `None` for a secret.
    pub value: Option<String>,
}

impl McpServerInput {
    pub(crate) fn definition(&self) -> McpServerDefinition {
        let settings = self
            .settings
            .iter()
            .map(|s| aitvaras_model::Setting {
                name: s.name.trim().to_owned(),
                value: match &s.value {
                    Some(value) => SettingValue::Plain(value.clone()),
                    None => SettingValue::Secret,
                },
            })
            .collect();
        let transport = match self.kind {
            McpServerKind::Stdio => McpTransport::Stdio {
                command: self.target.trim().to_owned(),
                args: self.args.clone(),
                env: settings,
            },
            McpServerKind::Http => McpTransport::Http {
                url: self.target.trim().to_owned(),
                headers: settings,
            },
        };
        McpServerDefinition {
            name: self.name.trim().to_owned(),
            transport,
            runs_locally_only: self.runs_locally_only,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum McpServersPatch {
    Reset { rows: Vec<McpServerRow> },
    Insert { index: u32, row: McpServerRow },
    Remove { index: u32 },
    Update { index: u32, row: McpServerRow },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait McpServersListener: Send + Sync {
    fn on_patches(&self, patches: Vec<McpServersPatch>);
}

pub(crate) struct McpServersScreen {
    pub(crate) listener: Arc<dyn McpServersListener>,
}

/// The screen's rows, read fresh.
pub(crate) fn load(store: &Store) -> Result<Vec<McpServerRow>, StoreError> {
    store.read(|conn| {
        let projects = ops::list_projects(conn)?;
        // One read per project, not per server and project.
        let mut on_in: Vec<HashSet<uuid::Uuid>> = Vec::with_capacity(projects.len());
        for project in &projects {
            on_in.push(
                mcp::servers_in_project(conn, project.id)?
                    .iter()
                    .map(|s| s.id)
                    .collect(),
            );
        }
        let mut rows = Vec::new();
        for server in mcp::list_mcp_servers(conn)? {
            let switches = projects
                .iter()
                .zip(&on_in)
                .map(|(project, on)| McpProjectSwitch {
                    project_id: project.id.to_string(),
                    project_name: project.name.clone(),
                    on: on.contains(&server.id),
                })
                .collect();
            let marks = mcp::tool_marks(conn, server.id)?
                .into_iter()
                .map(|(tool, mark)| McpToolRow {
                    tool,
                    mark: mark.risk.into(),
                    changed: false,
                    definition: mark.definition_hash.0,
                })
                .collect();
            rows.push(McpServerRow::new(&server, switches, marks));
        }
        Ok(rows)
    })
}

impl Screen for McpServersScreen {
    type Request = ();
    type State = Vec<McpServerRow>;
    type Patch = McpServersPatch;

    fn cares(&self, change: Change) -> bool {
        matches!(change, Change::McpServers | Change::Projects)
    }

    fn update(
        &mut self,
        store: &Store,
        _request: &(),
        previous: Option<&Vec<McpServerRow>>,
        _changes: &[Change],
    ) -> Result<(Vec<McpServerRow>, Vec<McpServersPatch>), StoreError> {
        let rows = load(store)?;
        let patches = match previous {
            None => vec![McpServersPatch::Reset { rows: rows.clone() }],
            Some(previous) => keyed_diff(previous, &rows, |row| row.id.clone())
                .into_iter()
                .map(|edit| match edit {
                    Edit::Insert { index, item } => McpServersPatch::Insert {
                        index: index as u32,
                        row: item,
                    },
                    Edit::Remove { index } => McpServersPatch::Remove {
                        index: index as u32,
                    },
                    Edit::Update { index, item } => McpServersPatch::Update {
                        index: index as u32,
                        row: item,
                    },
                })
                .collect(),
        };
        Ok((rows, patches))
    }

    fn deliver(&self, patches: Vec<McpServersPatch>) {
        self.listener.on_patches(patches);
    }
}

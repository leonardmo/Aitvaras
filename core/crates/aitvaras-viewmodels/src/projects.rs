//! The project list (the sidebar's folders). General comes first; the
//! others are sorted by name.

use std::sync::Arc;

use aitvaras_model::{MirrorSetting, Project, ProjectId, RunsOn, StorageMode};
use aitvaras_store::{Change, Store, StoreError, chats, drafts, ops, project_code};
use serde::{Deserialize, Serialize};

use crate::chats::ChatMode;
use crate::diff::{Edit, keyed_diff};
use crate::subscription::Screen;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ProjectRow {
    pub id: String,
    pub name: String,
    /// The built-in General project: it can't be deleted.
    pub is_general: bool,
    /// The folder its agents work in on this device, if one was chosen.
    pub folder: Option<String>,
    /// Mode inherited by new chats. Absent on older peers.
    #[serde(default)]
    pub mode: Option<ChatMode>,
    /// Where the project's files live (D22). Absent on older peers.
    #[serde(default)]
    pub storage: Option<ProjectStorage>,
    /// Which device new chats preselect. Absent on older peers.
    #[serde(default)]
    pub runs_on: Option<NewChatsRunOn>,
    /// Which devices keep mirrors of its chats (D11). Absent on older peers.
    #[serde(default)]
    pub mirrors: Option<ProjectMirrors>,
    /// What the user tells every agent in the project; empty for nothing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub instructions: String,
    /// The projects whose files its chats may read, besides its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub links: Vec<crate::ProjectLink>,
    /// Its icon, a name of the design set. Empty from an older peer: the
    /// app shows a folder.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub glyph: String,
    /// The user chose the icon; otherwise Aitvaras picked it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub glyph_chosen: bool,
    /// How long Full access lasts when the user picks it with a limit, from
    /// the settings of the device that has the row. Absent on older peers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub full_access_minutes: Option<u32>,
    /// [`ProjectRow::mode`] for a chat on a local model, which has no
    /// reviewer and so starts in Ask. Absent on older peers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub local_mode: Option<ChatMode>,
    /// The device (mesh ID, hex) the project was started for. New chats
    /// prefer it where [`ProjectRow::runs_on`] names no device the app can
    /// use. Absent for General, older projects and older peers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub created_on: Option<String>,
    /// How its folder on the device that has the row stands. Absent without
    /// a folder there, and on older peers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub setup: Option<crate::ProjectSetup>,
}

/// A project as the project page creates it: everything at once, so a
/// project never exists without a folder because a later step failed (J1).
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct NewProject {
    pub name: String,
    pub instructions: String,
    pub folder: NewProjectFolder,
    /// The device (mesh ID, hex) that gets the first folder when it isn't
    /// this one ([`NewProjectFolder::Elsewhere`]).
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub device: Option<String>,
}

/// Where a new project's agents work on this device.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum NewProjectFolder {
    /// `~/Aitvaras/Projects/<name>`, created if missing.
    Default,
    /// An existing folder the user picked.
    Existing { path: String },
    /// None here: the project only has a folder on another device.
    Elsewhere,
}

/// Which devices keep read-only mirrors of a project's chats (D11).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(tag = "on", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ProjectMirrors {
    AllDevices,
    /// These devices (mesh IDs, hex) and no others; copies pass on only
    /// through them, so the server is named too for it to relay.
    Selected {
        devices: Vec<String>,
    },
    Off,
}

impl From<MirrorSetting> for ProjectMirrors {
    fn from(setting: MirrorSetting) -> Self {
        match setting {
            MirrorSetting::AllDevices => ProjectMirrors::AllDevices,
            MirrorSetting::Selected { devices } => ProjectMirrors::Selected { devices },
            MirrorSetting::Off => ProjectMirrors::Off,
        }
    }
}

impl From<ProjectMirrors> for MirrorSetting {
    fn from(setting: ProjectMirrors) -> Self {
        match setting {
            ProjectMirrors::AllDevices => MirrorSetting::AllDevices,
            ProjectMirrors::Selected { devices } => MirrorSetting::Selected { devices },
            ProjectMirrors::Off => MirrorSetting::Off,
        }
    }
}

/// Where a project's files live, and so how a chat's files move (D22).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "mode",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ProjectStorage {
    Git,
    LinkedFolder,
    /// Files stay on this device (mesh ID, hex); chats run only there.
    OneDevice {
        device: String,
    },
}

impl From<StorageMode> for ProjectStorage {
    fn from(mode: StorageMode) -> Self {
        match mode {
            StorageMode::Git => ProjectStorage::Git,
            StorageMode::LinkedFolder => ProjectStorage::LinkedFolder,
            StorageMode::OneDevice { device } => ProjectStorage::OneDevice { device },
        }
    }
}

impl From<ProjectStorage> for StorageMode {
    fn from(mode: ProjectStorage) -> Self {
        match mode {
            ProjectStorage::Git => StorageMode::Git,
            ProjectStorage::LinkedFolder => StorageMode::LinkedFolder,
            ProjectStorage::OneDevice { device } => StorageMode::OneDevice { device },
        }
    }
}

/// "New chats run on" (devices-and-sync.md, "Where chats run").
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(tag = "on", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum NewChatsRunOn {
    /// The device the user starts the chat from.
    ThisDevice,
    /// One device (mesh ID, hex), such as the server.
    Device { device: String },
    /// The composer asks each time.
    Ask,
}

impl From<RunsOn> for NewChatsRunOn {
    fn from(on: RunsOn) -> Self {
        match on {
            RunsOn::ThisDevice => NewChatsRunOn::ThisDevice,
            RunsOn::Device { device } => NewChatsRunOn::Device { device },
            RunsOn::Ask => NewChatsRunOn::Ask,
        }
    }
}

impl From<NewChatsRunOn> for RunsOn {
    fn from(on: NewChatsRunOn) -> Self {
        match on {
            NewChatsRunOn::ThisDevice => RunsOn::ThisDevice,
            NewChatsRunOn::Device { device } => RunsOn::Device { device },
            NewChatsRunOn::Ask => RunsOn::Ask,
        }
    }
}

impl From<&Project> for ProjectRow {
    fn from(project: &Project) -> Self {
        ProjectRow {
            id: project.id.to_string(),
            name: project.name.clone(),
            is_general: project.id == ProjectId::GENERAL,
            folder: None,
            mode: Some(ChatMode::Auto),
            full_access_minutes: None,
            storage: Some(ProjectStorage::LinkedFolder),
            runs_on: Some(NewChatsRunOn::ThisDevice),
            mirrors: Some(ProjectMirrors::AllDevices),
            instructions: String::new(),
            links: Vec::new(),
            glyph: aitvaras_tools::glyphs::unset(project).to_owned(),
            glyph_chosen: false,
            local_mode: Some(ChatMode::Ask),
            created_on: None,
            setup: None,
        }
    }
}

/// Applied in order. Indexes refer to the list as it is after the patches
/// before it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ProjectsPatch {
    Reset { rows: Vec<ProjectRow> },
    Insert { index: u32, row: ProjectRow },
    Remove { index: u32 },
    Update { index: u32, row: ProjectRow },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait ProjectsListener: Send + Sync {
    fn on_patches(&self, patches: Vec<ProjectsPatch>);
}

pub(crate) struct ProjectsScreen {
    pub(crate) listener: Arc<dyn ProjectsListener>,
}

impl Screen for ProjectsScreen {
    type Request = ();
    type State = Vec<ProjectRow>;
    type Patch = ProjectsPatch;

    fn cares(&self, change: Change) -> bool {
        // Settings: a project's mode for new chats follows them (#232).
        matches!(
            change,
            Change::Projects | Change::Devices | Change::Settings
        )
    }

    fn update(
        &mut self,
        store: &Store,
        _request: &(),
        previous: Option<&Vec<ProjectRow>>,
        _changes: &[Change],
    ) -> Result<(Vec<ProjectRow>, Vec<ProjectsPatch>), StoreError> {
        let mut rows: Vec<ProjectRow> = store.read(|conn| {
            let minutes = u32::try_from(chats::full_access_ms(conn)? / 60_000).ok();
            ops::list_projects(conn)?
                .iter()
                .map(|project| {
                    let settings = ops::project_settings(conn, project.id)?;
                    let glyph = aitvaras_tools::glyphs::of_project(conn, project)?;
                    Ok(ProjectRow {
                        folder: chats::folder(conn, project.id)?,
                        mode: Some(chats::project_mode(conn, project.id)?.into()),
                        storage: Some(settings.storage.into()),
                        runs_on: Some(settings.runs_on.into()),
                        created_on: settings.created_on,
                        setup: project_code::get(conn, project.id)?.map(Into::into),
                        mirrors: Some(settings.mirrors.into()),
                        instructions: settings.instructions,
                        links: crate::links::of(conn, project.id)?,
                        glyph: glyph.name.to_owned(),
                        glyph_chosen: glyph.chosen,
                        full_access_minutes: minutes,
                        local_mode: Some(chats::start_mode(conn, project.id, "pi")?.into()),
                        ..ProjectRow::from(project)
                    })
                })
                .collect::<Result<_, StoreError>>()
        })?;
        // Stable: the others keep their order by name.
        rows.sort_by_key(|row| !row.is_general);
        let patches = match previous {
            None => vec![ProjectsPatch::Reset { rows: rows.clone() }],
            Some(previous) => keyed_diff(previous, &rows, |row| row.id.clone())
                .into_iter()
                .map(|edit| match edit {
                    Edit::Insert { index, item } => ProjectsPatch::Insert {
                        index: index as u32,
                        row: item,
                    },
                    Edit::Remove { index } => ProjectsPatch::Remove {
                        index: index as u32,
                    },
                    Edit::Update { index, item } => ProjectsPatch::Update {
                        index: index as u32,
                        row: item,
                    },
                })
                .collect(),
        };
        Ok((rows, patches))
    }

    fn deliver(&self, patches: Vec<ProjectsPatch>) {
        self.listener.on_patches(patches);
    }
}

/// Snapshot shown for confirmation. Its set of memory IDs is rechecked in
/// the same writer transaction as the tombstone.
#[derive(Debug, PartialEq, Eq)]
struct ProjectDeletion {
    project: ProjectId,
    name: String,
    memories: Vec<uuid::Uuid>,
}

impl ProjectDeletion {
    fn load(conn: &rusqlite::Connection, project: ProjectId) -> Result<Self, StoreError> {
        if project == ProjectId::GENERAL {
            return Err(StoreError::Refused("General can't be deleted."));
        }
        let row = ops::get_project(conn, project)?.ok_or(StoreError::NotFound("project"))?;
        if chats::project_has_chats(conn, project)? {
            return Err(StoreError::Refused("This project still has chats."));
        }
        Ok(Self {
            project,
            name: row.name,
            memories: aitvaras_store::memory::project_trash_targets(conn, project)?,
        })
    }

    fn summary(&self) -> String {
        match self.memories.len() {
            0 => format!(
                "Delete project “{}”. No memories will move to Trash.",
                self.name
            ),
            1 => format!("Delete project “{}” and move 1 memory to Trash.", self.name),
            count => format!(
                "Delete project “{}” and move {count} memories to Trash.",
                self.name
            ),
        }
    }
}

/// A local, one-use policy invocation. The gateway never exposes it.
#[derive(Debug)]
struct DeleteProject {
    store: Store,
    chats: Arc<aitvaras_chat::ChatService>,
    preview: Arc<ProjectDeletion>,
    definition: aitvaras_model::ToolDefinition,
}

#[async_trait::async_trait]
impl aitvaras_model::Tool for DeleteProject {
    fn definition(&self) -> &aitvaras_model::ToolDefinition {
        &self.definition
    }

    fn describe(&self, _: &serde_json::Value) -> String {
        self.preview.summary()
    }

    async fn run(
        &self,
        _: serde_json::Value,
    ) -> Result<aitvaras_model::ToolOutput, aitvaras_model::ToolError> {
        let preview = Arc::clone(&self.preview);
        let drafted = self
            .store
            .write(move |ctx| {
                let current = ProjectDeletion::load(ctx.conn(), preview.project)?;
                if current != *preview {
                    return Err(StoreError::Refused(
                        "The project or its memory list changed. Reopen Delete Project to check the new count.",
                    ));
                }
                let place = drafts::Place::NewChat(preview.project);
                let drafted = drafts::forget(ctx, place)?;
                ctx.delete_project(preview.project)?;
                Ok(drafted)
            })
            .await
            .map_err(|error| {
                let message = match error {
                    StoreError::NotFound(_) => "This project is already gone.",
                    StoreError::Refused(message) => message,
                    _ => "The project couldn't be deleted.",
                };
                aitvaras_model::ToolError::Failed(message.into())
            })?;
        self.chats.discard_attachments(drafted).await;
        Ok(aitvaras_model::ToolOutput {
            summary: self.preview.summary(),
            detail: None,
        })
    }
}

impl crate::Core {
    /// Requests a one-time project deletion. The approval includes the number
    /// of memories moved to Trash and leaves the project's files in place.
    pub async fn delete_project(
        &self,
        project: &str,
        confirm: impl FnOnce(String, String, u32) + Send + 'static,
    ) -> Result<bool, crate::CoreError> {
        use aitvaras_model::{InvocationId, Mode, Provenance, Risk, ToolDefinition, Trigger};
        use aitvaras_policy::{CallResult, ToolCall};

        let project = project
            .parse::<ProjectId>()
            .map_err(|_| crate::CoreError::not_found("project"))?;
        let store = self.store().clone();
        let preview = Arc::new(
            tokio::task::spawn_blocking({
                let store = store.clone();
                move || store.read(|conn| ProjectDeletion::load(conn, project))
            })
            .await
            .map_err(|_| crate::CoreError::Storage {
                message: "Reading the project was cancelled.".into(),
            })??,
        );
        let name = preview.name.clone();
        let count = u32::try_from(preview.memories.len()).unwrap_or(u32::MAX);
        let invocation = InvocationId::new(store.ids().as_ref());
        let tool = Arc::new(DeleteProject {
            store,
            chats: self.chats().clone(),
            preview,
            definition: ToolDefinition {
                name: "project.delete".into(),
                title: "Delete project".into(),
                description: "Remove the project and move its memories to Trash.".into(),
                risk: Risk::Confirmable,
                input_schema: serde_json::json!({"type": "object"}),
                annotations: None,
                always_asks: true,
            },
        });
        let result = self
            .engine()
            .invoke_tool_with_approval(
                invocation,
                tool,
                ToolCall {
                    tool: "project.delete".into(),
                    input: serde_json::Value::Null,
                    // No project grant can be issued for this one-time action.
                    project: None,
                    provenance: Provenance {
                        input: Some(project.to_string()),
                        trigger: Trigger::User,
                        ..Provenance::default()
                    },
                    chat_mode: false,
                    mode: Mode::Ask,
                },
                Some(Box::new(move |card, _| {
                    confirm(card.to_string(), name, count)
                })),
            )
            .await?;
        match result {
            CallResult::Succeeded(_) => Ok(true),
            CallResult::Denied { .. } | CallResult::Cancelled => Ok(false),
            other => Err(crate::CoreError::Invalid {
                message: other.message_for_agent(),
            }),
        }
    }
}

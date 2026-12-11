//! The project list (the sidebar's folders). General comes first; the
//! others are sorted by name.

use std::sync::Arc;

use aitvaras_model::{MirrorSetting, Project, ProjectId, RunsOn, StorageMode};
use aitvaras_store::{Change, Store, StoreError, chats, ops};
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
            storage: Some(ProjectStorage::LinkedFolder),
            runs_on: Some(NewChatsRunOn::ThisDevice),
            mirrors: Some(ProjectMirrors::AllDevices),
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
            ops::list_projects(conn)?
                .iter()
                .map(|project| {
                    let settings = ops::project_settings(conn, project.id)?;
                    Ok(ProjectRow {
                        folder: chats::folder(conn, project.id)?,
                        mode: Some(chats::project_mode(conn, project.id)?.into()),
                        storage: Some(settings.storage.into()),
                        runs_on: Some(settings.runs_on.into()),
                        mirrors: Some(settings.mirrors.into()),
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

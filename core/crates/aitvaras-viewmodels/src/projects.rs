//! The project list (the sidebar's folders).

use std::sync::Arc;

use aitvaras_model::Project;
use aitvaras_store::{Change, Store, StoreError, ops};
use serde::{Deserialize, Serialize};

use crate::diff::{Edit, keyed_diff};
use crate::subscription::Screen;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ProjectRow {
    pub id: String,
    pub name: String,
}

impl From<&Project> for ProjectRow {
    fn from(project: &Project) -> Self {
        ProjectRow {
            id: project.id.to_string(),
            name: project.name.clone(),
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
        change == Change::Projects
    }

    fn update(
        &mut self,
        store: &Store,
        _request: &(),
        previous: Option<&Vec<ProjectRow>>,
        _changes: &[Change],
    ) -> Result<(Vec<ProjectRow>, Vec<ProjectsPatch>), StoreError> {
        let rows: Vec<ProjectRow> = store
            .read(ops::list_projects)?
            .iter()
            .map(ProjectRow::from)
            .collect();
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

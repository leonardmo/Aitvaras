//! The folder picker's data: a peer's folders, listed for another device
//! (projects.md, "Storage modes"; ARCHITECTURE.md, "Server peer").
//!
//! Listing is a read, limited to what the peer's own user can read. Only
//! folders are listed, never file names or contents. A link to a folder
//! outside the listed one is left out, so the picker can't be walked out
//! of a folder through a symlink. Creating the default project folder
//! (`~/Aitvaras/Projects/<name>`) is a change and passes the policy.

use aitvaras_contain::Caught;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aitvaras_model::{ProjectId, Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_store::{Store, chats, ops};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// Most folders in one listing.
pub const MAX_ENTRIES: usize = 2000;
/// The policy tool that creates a project's default folder.
pub const CREATE_FOLDER_TOOL: &str = "files.create_project_folder";
/// The policy tool that sets (or removes) a project's folder on this peer
/// for another device.
pub const SET_FOLDER_TOOL: &str = "files.set_project_folder";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct FolderEntry {
    pub name: String,
    pub path: String,
    /// A git repository (has `.git`).
    pub is_git: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct FolderListing {
    /// The listed folder, with links resolved.
    pub path: String,
    pub parent: Option<String>,
    /// The peer user's home folder.
    pub home: String,
    pub is_git: bool,
    pub folders: Vec<FolderEntry>,
    /// More folders than [`MAX_ENTRIES`] were there.
    pub truncated: bool,
}

/// This peer user's home folder.
pub fn home_from_environment() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

fn cant_open() -> CoreError {
    CoreError::Invalid {
        message: "That folder can't be opened.".into(),
    }
}

/// Lists the folders in `path` (`home` when `None`).
pub async fn list(
    path: Option<String>,
    hidden: bool,
    home: PathBuf,
) -> Result<FolderListing, CoreError> {
    tokio::task::spawn_blocking(move || list_blocking(path, hidden, &home))
        .await
        .map_err(|_| cant_open())?
}

fn list_blocking(
    path: Option<String>,
    hidden: bool,
    home: &Path,
) -> Result<FolderListing, CoreError> {
    let requested = path.map_or_else(|| home.to_owned(), PathBuf::from);
    if !requested.is_absolute() {
        return Err(cant_open());
    }
    let folder = requested.canonicalize().map_err(|_| cant_open())?;
    if !folder.is_dir() {
        return Err(cant_open());
    }
    let mut folders = Vec::new();
    let mut truncated = false;
    for entry in std::fs::read_dir(&folder).map_err(|_| cant_open())? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !hidden && name.starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        let path = if kind.is_symlink() {
            // Only links that stay inside this folder.
            match path.canonicalize() {
                Ok(target) if target.starts_with(&folder) && target.is_dir() => target,
                _ => continue,
            }
        } else if kind.is_dir() {
            path
        } else {
            continue;
        };
        if folders.len() == MAX_ENTRIES {
            truncated = true;
            break;
        }
        folders.push(FolderEntry {
            is_git: path.join(".git").exists(),
            path: path.to_string_lossy().into_owned(),
            name,
        });
    }
    folders.sort_by_key(|f| f.name.to_lowercase());
    Ok(FolderListing {
        is_git: folder.join(".git").exists(),
        parent: folder.parent().map(|p| p.to_string_lossy().into_owned()),
        path: folder.to_string_lossy().into_owned(),
        home: home.to_string_lossy().into_owned(),
        folders,
        truncated,
    })
}

/// The default folder for `project`, skipping ones that are already another
/// project's folder here, or General's (`~/Aitvaras/Projects/general` on a
/// server): `<name>`, then `<name> 2`, `<name> 3`, … Names are compared
/// without case, as macOS and Windows file systems do. An existing folder
/// nobody uses is adopted (the user may have put files there).
pub fn free_default_folder(
    home: &Path,
    name: &str,
    project: ProjectId,
    used: &[(ProjectId, String)],
) -> Option<PathBuf> {
    let general = home.join("Aitvaras").join("Projects").join("general");
    let taken = |path: &Path| {
        let key = path.to_string_lossy().to_lowercase();
        (project != ProjectId::GENERAL && key == general.to_string_lossy().to_lowercase())
            || used
                .iter()
                .any(|(other, p)| *other != project && p.to_lowercase() == key)
    };
    (1..1000).find_map(|n| {
        let candidate = if n == 1 {
            default_folder(home, name)
        } else {
            default_folder(home, &format!("{name} {n}"))
        };
        (!taken(&candidate)).then_some(candidate)
    })
}

/// `~/Aitvaras/Projects/<name>`, with the name made safe for a folder.
pub fn default_folder(home: &Path, project_name: &str) -> PathBuf {
    let mut name: String = project_name
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .trim_matches('.')
        .chars()
        .take(100)
        .collect();
    if name.trim().is_empty() {
        name = "Project".into();
    }
    home.join("Aitvaras").join("Projects").join(name)
}

/// `files.create_project_folder`: creates the project's default folder on
/// this peer and makes it the project's folder here.
#[derive(Debug)]
pub struct CreateFolderTool {
    store: Store,
    home: PathBuf,
    definition: ToolDefinition,
}

impl CreateFolderTool {
    pub fn new(store: Store, home: PathBuf) -> Arc<Self> {
        Arc::new(CreateFolderTool {
            store,
            home,
            definition: ToolDefinition {
                name: CREATE_FOLDER_TOOL.to_owned(),
                title: "Create a project folder".to_owned(),
                description: "Creates ~/Aitvaras/Projects/<project> on this device and uses it \
                              as the project's folder here."
                    .to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": {"project": {"type": "string"}}
                }),
                annotations: None,
                always_asks: false,
            },
        })
    }
}

#[derive(Deserialize)]
struct CreateInput {
    project: ProjectId,
}

#[async_trait]
impl Tool for CreateFolderTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &serde_json::Value) -> String {
        "Create the project's folder in ~/Aitvaras/Projects".to_owned()
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let input: CreateInput =
            serde_json::from_value(input).map_err(|e| ToolError::InvalidInput(e.to_string()))?;
        let store = self.store.clone();
        let project = input.project;
        let found =
            tokio::task::spawn_blocking(move || store.read(|conn| ops::get_project(conn, project)))
                .await
                .map_err(|e| ToolError::Failed(Caught::from(e).to_string()))?
                .map_err(|e| ToolError::Failed(e.to_string()))?
                .ok_or_else(|| ToolError::Failed("There's no such project.".into()))?;
        let reader = self.store.clone();
        let used = tokio::task::spawn_blocking(move || reader.read(chats::folders))
            .await
            .map_err(|e| ToolError::Failed(Caught::from(e).to_string()))?
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        let folder = free_default_folder(&self.home, &found.name, project, &used)
            .ok_or_else(|| ToolError::Failed("No free folder name is left.".into()))?;
        tokio::fs::create_dir_all(&folder)
            .await
            .map_err(|_| ToolError::Failed("The folder can't be created.".into()))?;
        let path = folder.to_string_lossy().into_owned();
        let stored = path.clone();
        self.store
            .write(move |ctx| chats::set_folder(ctx, project, Some(&stored)))
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        Ok(ToolOutput {
            summary: format!("Created {path}"),
            detail: Some(path),
        })
    }
}

/// `files.set_project_folder`: sets (or with `null` removes) the project's
/// folder on this peer. Another device picks it through the folder picker;
/// moving where agents work is a change, so it passes the policy (D14).
#[derive(Debug)]
pub struct SetFolderTool {
    store: Store,
    definition: ToolDefinition,
}

impl SetFolderTool {
    pub fn new(store: Store) -> Arc<Self> {
        Arc::new(SetFolderTool {
            store,
            definition: ToolDefinition {
                name: SET_FOLDER_TOOL.to_owned(),
                title: "Set a project folder".to_owned(),
                description: "Sets the folder a project's agents work in on this device."
                    .to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "project": {"type": "string"},
                        "folder": {"type": ["string", "null"]}
                    }
                }),
                annotations: None,
                always_asks: false,
            },
        })
    }
}

#[derive(Deserialize)]
struct SetInput {
    project: ProjectId,
    folder: Option<String>,
}

#[async_trait]
impl Tool for SetFolderTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &serde_json::Value) -> String {
        match input.get("folder").and_then(|f| f.as_str()) {
            Some(folder) => format!("Use {folder} as the project's folder"),
            None => "Remove the project's folder".to_owned(),
        }
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let input: SetInput =
            serde_json::from_value(input).map_err(|e| ToolError::InvalidInput(e.to_string()))?;
        if let Some(folder) = &input.folder {
            let path = PathBuf::from(folder);
            let is_dir = tokio::fs::metadata(&path)
                .await
                .map(|m| m.is_dir())
                .unwrap_or(false);
            if !path.is_absolute() || !is_dir {
                return Err(ToolError::Failed("Choose an existing folder.".into()));
            }
        }
        let store = self.store.clone();
        let project = input.project;
        tokio::task::spawn_blocking(move || store.read(|conn| ops::get_project(conn, project)))
            .await
            .map_err(|e| ToolError::Failed(Caught::from(e).to_string()))?
            .map_err(|e| ToolError::Failed(e.to_string()))?
            .ok_or_else(|| ToolError::Failed("There's no such project.".into()))?;
        let stored = input.folder.clone();
        self.store
            .write(move |ctx| chats::set_folder(ctx, project, stored.as_deref()))
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        Ok(match input.folder {
            Some(folder) => ToolOutput {
                summary: format!("Set the folder to {folder}"),
                detail: Some(folder),
            },
            None => ToolOutput {
                summary: "Removed the folder".to_owned(),
                detail: None,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_default_folder_never_takes_another_projects_or_generals() {
        let home = Path::new("/home/user");
        let projects = home.join("Aitvaras/Projects");
        let (a, b) = (
            ProjectId(uuid::Uuid::from_u128(1)),
            ProjectId(uuid::Uuid::from_u128(2)),
        );
        let used = vec![(a, projects.join("Thesis").to_string_lossy().into_owned())];
        assert_eq!(
            free_default_folder(home, "Thesis", a, &used),
            Some(projects.join("Thesis"))
        );
        assert_eq!(
            free_default_folder(home, "thesis", b, &used),
            Some(projects.join("thesis 2"))
        );
        assert_eq!(
            free_default_folder(home, "general", b, &[]),
            Some(projects.join("general 2"))
        );
        assert_eq!(
            free_default_folder(home, "General", ProjectId::GENERAL, &[]),
            Some(projects.join("General"))
        );
    }

    #[test]
    fn default_folders_are_one_safe_name_under_aitvaras_projects() {
        let home = Path::new("/home/user");
        assert_eq!(
            default_folder(home, "Studium"),
            Path::new("/home/user/Aitvaras/Projects/Studium")
        );
        assert_eq!(
            default_folder(home, "../../etc"),
            Path::new("/home/user/Aitvaras/Projects/-..-etc")
        );
        assert_eq!(
            default_folder(home, " .. "),
            Path::new("/home/user/Aitvaras/Projects/Project")
        );
    }

    #[test]
    fn listing_shows_folders_only_and_skips_links_that_leave_the_folder() {
        let outside = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("repo")).unwrap();
        std::fs::create_dir(root.join("repo/.git")).unwrap();
        std::fs::create_dir(root.join("plain")).unwrap();
        std::fs::create_dir(root.join(".hidden")).unwrap();
        std::fs::write(root.join("file.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("escape")).unwrap();
        std::os::unix::fs::symlink(root.join("plain"), root.join("inside")).unwrap();

        let listing = list_blocking(Some(root.to_string_lossy().into()), false, root).unwrap();
        let names: Vec<&str> = listing.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["inside", "plain", "repo"]);
        assert!(
            listing
                .folders
                .iter()
                .find(|f| f.name == "repo")
                .unwrap()
                .is_git
        );

        let with_hidden = list_blocking(Some(root.to_string_lossy().into()), true, root).unwrap();
        assert!(with_hidden.folders.iter().any(|f| f.name == ".hidden"));

        assert!(list_blocking(Some("relative/path".into()), false, root).is_err());
        assert!(
            list_blocking(
                Some(root.join("file.txt").to_string_lossy().into()),
                false,
                root
            )
            .is_err()
        );
        assert!(
            list_blocking(
                Some(root.join("missing").to_string_lossy().into()),
                false,
                root
            )
            .is_err()
        );
    }
}

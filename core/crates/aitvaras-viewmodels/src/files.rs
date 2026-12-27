//! A project's files, viewed from another device (projects.md, "Viewing
//! files on another device"): read-only, inside the project's folder, and
//! only for a device that may use this one.

use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aitvaras_chat::attachments::clean_name;
use aitvaras_contain::lock;
use aitvaras_mesh::DeviceId;
use aitvaras_model::ProjectId;
use aitvaras_store::{chats, ops};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use uuid::Uuid;

use crate::core::{Core, RemoteDevice, project_id, unexpected};
use crate::error::CoreError;
use crate::remote::attachments::{
    Audited, Scratch, TRANSFER_TIMEOUT, audited, download_file, file_chunk, file_error, file_info,
    hash_hex, on_disk,
};
use crate::remote::wire::{Action, Reply};

/// The policy's name for giving a file to another device to view.
pub const SHARE_FILE_TOOL: &str = "project.file.share";
/// The policy's name for receiving it.
pub const VIEW_FILE_TOOL: &str = "project.file.view";

/// Files and folders a listing holds at most.
pub const MAX_ENTRIES: usize = 2000;
/// The largest file that opens.
const MAX_FILE: u64 = 400 * 1024 * 1024;
const MAX_LEASES: usize = 64;

/// One folder of a project, folders first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFiles {
    pub entries: Vec<ProjectFile>,
    /// More than [`MAX_ENTRIES`] were there.
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFile {
    pub name: String,
    /// Relative to the project's folder, `/`-separated.
    pub path: String,
    pub is_folder: bool,
    /// 0 for a folder.
    pub bytes: u64,
    /// Milliseconds since the Unix epoch.
    pub modified_ms: u64,
}

/// One file another device opens now. Its pieces need this lease, which
/// only a logged call gives.
pub(crate) struct FileLease {
    to: DeviceId,
    path: PathBuf,
    bytes: u64,
    expires: Instant,
}

fn no_file() -> CoreError {
    CoreError::Invalid {
        message: "That file isn't in the project's folder.".into(),
    }
}

/// Git's own folder: its settings may hold a login, and nobody views it.
pub(crate) fn is_git_dir(name: &str) -> bool {
    name.eq_ignore_ascii_case(".git")
}

/// `path` inside `root`, with no link on the way. `path` comes from another
/// device.
fn inside(root: &Path, path: &str) -> Result<PathBuf, CoreError> {
    let root = root.canonicalize().map_err(|_| no_file())?;
    let mut target = root.clone();
    for part in Path::new(path).components() {
        match part {
            Component::Normal(name) if !name.to_str().is_none_or(is_git_dir) => target.push(name),
            _ => return Err(no_file()),
        }
    }
    let real = target.canonicalize().map_err(|_| no_file())?;
    // A link anywhere on the way changes the path. So does another spelling
    // of a name on a disk that ignores case: a listing gives the right one.
    if real != target || !real.starts_with(&root) {
        return Err(no_file());
    }
    Ok(real)
}

fn list(root: &Path, path: &str, hidden: bool) -> Result<ProjectFiles, CoreError> {
    let folder = inside(root, path)?;
    let unreadable = |_| CoreError::Invalid {
        message: "That folder can't be opened.".into(),
    };
    let mut entries = Vec::new();
    let mut truncated = false;
    for entry in std::fs::read_dir(&folder).map_err(unreadable)?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if is_git_dir(&name) || (!hidden && name.starts_with('.')) {
            continue;
        }
        // Of the link itself, so links and pipes stay out.
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_dir() && !meta.is_file() {
            continue;
        }
        if entries.len() == MAX_ENTRIES {
            truncated = true;
            break;
        }
        entries.push(ProjectFile {
            path: match path {
                "" => name.clone(),
                _ => format!("{path}/{name}"),
            },
            name,
            is_folder: meta.is_dir(),
            bytes: if meta.is_file() { meta.len() } else { 0 },
            modified_ms: meta
                .modified()
                .ok()
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |at| at.as_millis() as u64),
        });
    }
    entries.sort_by_key(|entry| (!entry.is_folder, entry.name.to_lowercase()));
    Ok(ProjectFiles { entries, truncated })
}

impl Core {
    async fn project_root(&self, project: ProjectId) -> Result<PathBuf, CoreError> {
        let folder = self
            .read_blocking(move |conn| {
                if !ops::project_is_live(conn, project)? {
                    return Ok(None);
                }
                chats::folder(conn, project)
            })
            .await?;
        folder.map(PathBuf::from).ok_or_else(|| CoreError::Invalid {
            message: "The project has no folder on that device.".into(),
        })
    }

    pub(crate) async fn list_project_files(
        &self,
        project: &str,
        path: String,
        hidden: bool,
    ) -> Result<ProjectFiles, CoreError> {
        let root = self.project_root(project_id(project)?).await?;
        on_disk(move || list(&root, &path, hidden)).await
    }

    /// Lets `to` read one file for a while, through this device's policy.
    pub(crate) async fn share_project_file(
        &self,
        project: &str,
        path: String,
        to: DeviceId,
    ) -> Result<Reply, CoreError> {
        let project = project_id(project)?;
        let root = self.project_root(project).await?;
        let what = Audited {
            name: SHARE_FILE_TOOL,
            title: format!("Show {} a file of the project", self.device_name(&to)),
            input: serde_json::json!({ "path": path, "to": to.to_hex() }),
            chat: None,
            project: Some(project),
            reference: format!("request from device {}", short(&to)),
        };
        let file = on_disk(move || {
            let file = inside(&root, &path)?;
            if file.is_file() {
                Ok(file)
            } else {
                Err(no_file())
            }
        })
        .await?;
        let leases = self.file_leases.clone();
        audited(self, what, async move {
            let info = file_info(&file, MAX_FILE).await?;
            let now = Instant::now();
            let mut leases = lock(&leases);
            leases.retain(|_, lease| lease.expires > now);
            if leases.len() >= MAX_LEASES {
                return Err(CoreError::Invalid {
                    message: "Too many files are being opened. Try again in a moment.".into(),
                });
            }
            let lease = Uuid::new_v4();
            leases.insert(
                lease,
                FileLease {
                    to,
                    path: file,
                    bytes: info.bytes,
                    expires: now + TRANSFER_TIMEOUT,
                },
            );
            Ok(Reply::ProjectFile { lease, info })
        })
        .await
    }

    /// A piece of a file `to` was let read. The caller made sure that it
    /// may still use this device.
    pub(crate) async fn project_file_chunk(
        &self,
        lease: Uuid,
        offset: u64,
        to: DeviceId,
    ) -> Result<Reply, CoreError> {
        let found = {
            let mut leases = lock(&self.file_leases);
            let now = Instant::now();
            leases
                .get_mut(&lease)
                .filter(|lease| lease.to == to && lease.expires > now)
                .map(|lease| {
                    lease.expires = now + TRANSFER_TIMEOUT;
                    (lease.path.clone(), lease.bytes)
                })
        };
        let (path, bytes) = found.ok_or_else(no_file)?;
        // Still the file itself, not a link put in its place since.
        let same = path.clone();
        on_disk(move || match same.canonicalize() {
            Ok(real) if real == same => Ok(()),
            _ => Err(no_file()),
        })
        .await?;
        file_chunk(&path, bytes, offset).await
    }
}

impl RemoteDevice {
    /// One folder of the project there (`""` for its own).
    pub async fn list_project_files(
        &self,
        project: &str,
        path: &str,
        hidden: bool,
    ) -> Result<ProjectFiles, CoreError> {
        match self
            .act(Action::ListProjectFiles {
                project: project.to_owned(),
                path: path.to_owned(),
                hidden,
            })
            .await?
        {
            Reply::ProjectFiles { files } => Ok(files),
            _ => Err(unexpected()),
        }
    }

    /// Gets a read-only copy of one file there and returns where it is.
    pub async fn open_project_file(&self, project: &str, path: &str) -> Result<String, CoreError> {
        let core = self.local()?;
        let id = project_id(project)?;
        let from = self.device();
        let Reply::ProjectFile { lease, info } = self
            .act(Action::OpenProjectFile {
                project: project.to_owned(),
                path: path.to_owned(),
            })
            .await?
        else {
            return Err(unexpected());
        };
        // Named here: what the other device says never becomes a path.
        let name = clean_name(path.rsplit('/').next().unwrap_or_default());
        let key = format!("{}/{id}/{path}/{}", from.to_hex(), info.sha256);
        let cache = core.chats().attachments().root().join("cache");
        let folder = cache
            .join("project-files")
            .join(hash_hex(&Sha256::digest(key)));
        let file = folder.join(&name);
        if file_info(&file, MAX_FILE)
            .await
            .is_ok_and(|kept| kept == info)
        {
            return Ok(file.to_string_lossy().into_owned());
        }
        let what = Audited {
            name: VIEW_FILE_TOOL,
            title: format!("Open a file of the project on {}", core.device_name(&from)),
            input: serde_json::json!({ "path": path, "from": from.to_hex() }),
            chat: None,
            project: Some(id),
            reference: format!("file from device {}", short(&from)),
        };
        let remote = self.clone();
        let scratch = cache.join("project-files").join(Uuid::new_v4().to_string());
        audited(&core, what, async move {
            // Goes with what is in it unless the whole file arrived.
            let scratch = Scratch(scratch);
            let arriving = scratch.0.join(&name);
            let pull = |offset| {
                let remote = remote.clone();
                async move { remote.act(Action::ProjectFileChunk { lease, offset }).await }
            };
            tokio::time::timeout(
                TRANSFER_TIMEOUT * 6,
                download_file(&arriving, &info, MAX_FILE, pull),
            )
            .await
            .map_err(|_| CoreError::Invalid {
                message: "The file didn't arrive in time.".into(),
            })??;
            let read_only = std::fs::Permissions::from_mode(0o400);
            tokio::fs::set_permissions(&arriving, read_only)
                .await
                .map_err(file_error)?;
            let _ = tokio::fs::remove_dir_all(&folder).await;
            tokio::fs::create_dir_all(&folder)
                .await
                .map_err(file_error)?;
            tokio::fs::rename(&arriving, &file)
                .await
                .map_err(file_error)?;
            Ok(file.to_string_lossy().into_owned())
        })
        .await
    }
}

fn short(id: &DeviceId) -> String {
    id.to_hex().chars().take(12).collect()
}

/// The file's time as the other device has it, within what this one can say.
pub(crate) fn at_seconds(mtime: i64) -> SystemTime {
    let after = Duration::from_secs(mtime.max(0) as u64);
    UNIX_EPOCH.checked_add(after).unwrap_or(UNIX_EPOCH)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_path_from_another_device_stays_in_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("site");
        std::fs::create_dir_all(root.join("docs/.git")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("docs/a.txt"), "a").unwrap();
        std::fs::write(root.join(".git/config"), "secret").unwrap();
        std::fs::write(root.join(".env"), "KEY=1").unwrap();
        std::fs::write(dir.path().join("outside.txt"), "no").unwrap();
        std::os::unix::fs::symlink(dir.path(), root.join("up")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("outside.txt"), root.join("link")).unwrap();
        for good in ["", "docs", "docs/a.txt", ".env"] {
            assert!(inside(&root, good).is_ok(), "{good}");
        }
        for bad in [
            "..",
            "../outside.txt",
            "docs/../../outside.txt",
            "/etc/passwd",
            "up/outside.txt",
            "up",
            "link",
            ".git",
            ".git/config",
            ".GIT/config",
            "docs/.git",
            "missing",
        ] {
            assert!(inside(&root, bad).is_err(), "{bad}");
        }
        let names = |hidden| -> Vec<String> {
            let files = list(&root, "", hidden).unwrap();
            files.entries.into_iter().map(|entry| entry.path).collect()
        };
        assert_eq!(names(false), ["docs"]);
        assert_eq!(names(true), ["docs", ".env"]);
        assert_eq!(
            list(&root, "docs", false).unwrap().entries[0].path,
            "docs/a.txt"
        );
    }
}

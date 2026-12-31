//! A project's files, viewed from another device (projects.md, "Viewing
//! files on another device"): read-only, inside the project's folder, and
//! only for a device that may use this one.

use std::collections::HashMap;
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
use crate::remote::wire::{Action, PartInfo, Reply};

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

/// What `to` may read with `lease`, which then holds for a while longer.
fn read_on(
    leases: &mut HashMap<Uuid, FileLease>,
    lease: Uuid,
    to: DeviceId,
    now: Instant,
) -> Option<(PathBuf, u64)> {
    let lease = leases
        .get_mut(&lease)
        .filter(|lease| lease.to == to && lease.expires > now)?;
    lease.expires = now + TRANSFER_TIMEOUT;
    Some((lease.path.clone(), lease.bytes))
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
        self.lease_file(what, file, MAX_FILE, to).await
    }

    /// Logs that `to` gets `file` and answers with the lease for its pieces.
    pub(crate) async fn lease_file(
        &self,
        what: Audited<'_>,
        file: PathBuf,
        max: u64,
        to: DeviceId,
    ) -> Result<Reply, CoreError> {
        let leases = self.file_leases.clone();
        audited(self, what, async move {
            let info = file_info(&file, max).await?;
            let now = Instant::now();
            let mut leases = lock(&leases);
            leases.retain(|_, lease| lease.expires > now);
            // The one nobody read from for longest makes room.
            if leases.len() >= MAX_LEASES
                && let Some(oldest) = leases
                    .iter()
                    .min_by_key(|(_, lease)| lease.expires)
                    .map(|(&id, _)| id)
            {
                leases.remove(&oldest);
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
        let found = read_on(&mut lock(&self.file_leases), lease, to, Instant::now());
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
        audited(&core, what, async move {
            let within = TRANSFER_TIMEOUT * 6;
            let got = remote.fetch(lease, &info, MAX_FILE, within, &folder, &name, |_| true);
            got.await
        })
        .await
    }

    /// Brings a leased file into `folder`, read-only, once all of it arrived
    /// and it is what it should be (`fits`). Returns where it is.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn fetch(
        &self,
        lease: Uuid,
        info: &PartInfo,
        max: u64,
        within: Duration,
        folder: &Path,
        name: &str,
        fits: fn(&Path) -> bool,
    ) -> Result<String, CoreError> {
        // Goes with what is in it unless the whole file arrived.
        let scratch = Scratch(folder.with_file_name(Uuid::new_v4().to_string()));
        let arriving = scratch.0.join(name);
        let pull = |offset| {
            let remote = self.clone();
            async move { remote.act(Action::ProjectFileChunk { lease, offset }).await }
        };
        tokio::time::timeout(within, download_file(&arriving, info, max, pull))
            .await
            .map_err(|_| CoreError::Invalid {
                message: "The file didn't arrive in time.".into(),
            })??;
        let checked = arriving.clone();
        on_disk(move || {
            if fits(&checked) {
                Ok(())
            } else {
                Err(CoreError::Invalid {
                    message: "What arrived isn't the kind of file it should be.".into(),
                })
            }
        })
        .await?;
        let read_only = std::fs::Permissions::from_mode(0o400);
        tokio::fs::set_permissions(&arriving, read_only)
            .await
            .map_err(file_error)?;
        tokio::fs::create_dir_all(folder)
            .await
            .map_err(file_error)?;
        // In one step: another call may have brought the same file.
        let file = folder.join(name);
        tokio::fs::rename(&arriving, &file)
            .await
            .map_err(file_error)?;
        Ok(file.to_string_lossy().into_owned())
    }
}

pub(crate) fn short(id: &DeviceId) -> String {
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
    fn a_lease_is_one_devices_and_ends_when_nobody_reads() {
        let id = |byte| DeviceId::from_hex(&hash_hex(&[byte; 32])).unwrap();
        let (lease, start) = (Uuid::new_v4(), Instant::now());
        let mut leases = HashMap::from([(
            lease,
            FileLease {
                to: id(1),
                path: "a.png".into(),
                bytes: 3,
                expires: start + TRANSFER_TIMEOUT,
            },
        )]);
        let second = Duration::from_secs(1);
        let last = start + TRANSFER_TIMEOUT - second;
        assert!(read_on(&mut leases, lease, id(2), start).is_none());
        assert!(read_on(&mut leases, Uuid::new_v4(), id(1), start).is_none());
        assert!(read_on(&mut leases, lease, id(1), last).is_some());
        // Longer by what was read, and then over.
        let later = last + TRANSFER_TIMEOUT;
        assert!(read_on(&mut leases, lease, id(1), later - second).is_some());
        let expired = later - second + TRANSFER_TIMEOUT;
        assert!(read_on(&mut leases, lease, id(1), expired).is_none());
    }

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

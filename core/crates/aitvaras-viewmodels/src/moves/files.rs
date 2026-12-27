//! A project's files for the one device they are to live on (projects.md,
//! "Copying the files to the one device"): what is in the folder now, piece
//! by piece, and a repository's branch as a bundle.

use std::os::unix::fs::PermissionsExt;
use std::path::Component;

use aitvaras_chat::git::{CloneError, Contents, RepoAddress, Staging};
use serde::{Deserialize, Serialize};

use super::lend::from_peer;
use super::*;
use crate::files::{at_seconds, is_git_dir};
use crate::remote::attachments::{download_into, file_error, on_disk};
use crate::remote::wire::FilesOffer;

const MAX_LIST: u64 = 64 * 1024 * 1024;
const MAX_FILES: usize = 200_000;
/// Files on their way at once.
const LANES: usize = 4;

#[derive(Debug, Serialize, Deserialize)]
struct Listed {
    /// Relative to the folder, `/`-separated.
    path: String,
    info: PartInfo,
    /// Seconds since the Unix epoch.
    mtime: i64,
    /// Whether it can be run.
    run: bool,
    /// Only its owner reads it.
    #[serde(default)]
    private: bool,
}

struct Found {
    file: PathBuf,
    path: String,
    mtime: i64,
    run: bool,
    private: bool,
}

/// Every file of `folder` (blocking), without links, without what git keeps
/// for itself. What can't be read ends it: nothing is left out in silence.
fn walk(folder: &Path) -> Result<Vec<Found>, CoreError> {
    let mut found = Vec::new();
    let mut stack = vec![(folder.to_path_buf(), String::new())];
    while let Some((dir, inside)) = stack.pop() {
        let unreadable = |name: &str, error: std::io::Error| {
            let at = format!("{inside}{name}");
            invalid(format!("“{}” can't be read: {error}", clean(&at)))
        };
        for entry in dir.read_dir().map_err(|error| unreadable("", error))? {
            let entry = entry.map_err(|error| unreadable("", error))?;
            let name = entry.file_name();
            let shown = name.to_string_lossy();
            let meta = entry
                .metadata()
                .map_err(|error| unreadable(&shown, error))?;
            if is_git_dir(&shown) || !(meta.is_dir() || meta.is_file()) {
                continue;
            }
            let Some(name) = name.to_str() else {
                return Err(invalid(format!(
                    "The name of “{}” can't be written on every device.",
                    clean(&format!("{inside}{shown}"))
                )));
            };
            let path = format!("{inside}{name}");
            if meta.is_dir() {
                stack.push((entry.path(), format!("{path}/")));
                continue;
            }
            if found.len() == MAX_FILES {
                return Err(invalid(format!(
                    "The folder has more than {MAX_FILES} files, too many to copy."
                )));
            }
            found.push(Found {
                file: entry.path(),
                path,
                mtime: meta
                    .modified()
                    .ok()
                    .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |at| at.as_secs() as i64),
                run: meta.permissions().mode() & 0o100 != 0,
                private: meta.permissions().mode() & 0o077 == 0,
            });
        }
    }
    Ok(found)
}

/// Where a file named by another device goes: inside `folder`, and never
/// into its repository.
fn target(folder: &Path, path: &str) -> Option<PathBuf> {
    let relative = Path::new(path);
    let mut parts = 0;
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return None;
        };
        // Some disks leave characters out of a name.
        let plain: String = name.to_str()?.chars().filter(char::is_ascii).collect();
        if is_git_dir(&plain) {
            return None;
        }
        parts += 1;
    }
    (parts > 0 && !path.contains('\0')).then(|| folder.join(relative))
}

/// Lists and hashes what is in `folder` now.
pub(super) async fn pack(
    folder: PathBuf,
    scratch: &Path,
) -> Result<(PartInfo, HashMap<MovePart, Part>), CoreError> {
    let found = on_disk(move || walk(&folder)).await?;
    if found.is_empty() {
        return Err(invalid("This project's files aren't here."));
    }
    let mut parts = HashMap::new();
    let mut list = Vec::with_capacity(found.len());
    for (index, file) in found.into_iter().enumerate() {
        let info = file_info(&file.file, u64::MAX)
            .await
            .map_err(|error| invalid(format!("“{}”: {error}", clean(&file.path))))?;
        parts.insert(
            MovePart::AttachmentFile(index as u32),
            Part::File(file.file, info.bytes),
        );
        list.push(Listed {
            path: file.path,
            info,
            mtime: file.mtime,
            run: file.run,
            private: file.private,
        });
    }
    let data = serde_json::to_vec(&list).map_err(|error| invalid(error.to_string()))?;
    let info = PartInfo {
        bytes: data.len() as u64,
        sha256: sha256_hex(&data),
    };
    if info.bytes > MAX_LIST {
        return Err(invalid("The folder has too many files to copy."));
    }
    // As a file, which goes in pieces: a long list is more than one message
    // may hold.
    let at = scratch.join("files.json");
    tokio::fs::write(&at, &data).await.map_err(file_error)?;
    parts.insert(MovePart::Attachments, Part::File(at, info.bytes));
    Ok((info, parts))
}

/// Takes out what git checked out: the files as they are on the other device
/// come instead.
fn only_repository(folder: &Path) -> std::io::Result<()> {
    for entry in folder.read_dir()? {
        let entry = entry?;
        if entry.file_name() == ".git" {
            continue;
        }
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

impl Mover {
    /// Fetches what `device` offered into `staging`.
    pub(crate) async fn fetch_files(
        &self,
        device: DeviceId,
        offer: &FilesOffer,
        staging: &Staging,
    ) -> Result<(), CloneError> {
        let id: Uuid = offer
            .id
            .parse()
            .map_err(|_| CloneError::Other("A broken offer arrived.".into()))?;
        let root = staging.path().to_path_buf();
        if let Some(code) = &offer.code {
            let address = offer.address.as_deref().and_then(RepoAddress::parse);
            self.fetch_branch(device, code, staging, address.as_ref(), false)
                .await?;
            let root = root.clone();
            on_disk(move || only_repository(&root).map_err(file_error))
                .await
                .map_err(from_peer)?;
        }
        let list = self
            .download(device, id, MovePart::Attachments, &offer.list, MAX_LIST)
            .await
            .map_err(from_peer)?;
        let list: Vec<Listed> = serde_json::from_slice(&list)
            .map_err(|_| CloneError::Other("A broken list of files arrived.".into()))?;
        if list.len() > MAX_FILES {
            return Err(CloneError::Other("Too many files were offered.".into()));
        }
        // Many small files would take a round trip each, one after another.
        let lane = |lane: usize| {
            let (root, list) = (&root, &list);
            async move {
                for (index, file) in list.iter().enumerate().skip(lane).step_by(LANES) {
                    let to = target(root, &file.path)
                        .ok_or_else(|| CloneError::Other("A broken file name arrived.".into()))?;
                    self.fetch_file(device, id, index as u32, file, to)
                        .await
                        .map_err(|error| match from_peer(error) {
                            CloneError::Other(why) => {
                                CloneError::Other(format!("“{}”: {why}", clean(&file.path)))
                            }
                            other => other,
                        })?;
                }
                Ok::<(), CloneError>(())
            }
        };
        tokio::try_join!(lane(0), lane(1), lane(2), lane(3))?;
        if offer.code.is_some() {
            // Only now: no file above was written through one.
            git::restore_links(&root).await;
        }
        Ok(())
    }

    async fn fetch_file(
        &self,
        device: DeviceId,
        id: Uuid,
        index: u32,
        file: &Listed,
        to: PathBuf,
    ) -> Result<(), CoreError> {
        if let Some(folder) = to.parent() {
            tokio::fs::create_dir_all(folder)
                .await
                .map_err(file_error)?;
        }
        // Never over another one, which two names can mean on some disks.
        let mut out = tokio::fs::File::create_new(&to).await.map_err(file_error)?;
        let part = MovePart::AttachmentFile(index);
        download_into(&file.info, file.info.bytes, &mut out, |offset| {
            self.fetch_part(device, id, part, offset)
        })
        .await?;
        let out = out.into_std().await;
        let (run, private, mtime) = (file.run, file.private, file.mtime);
        on_disk(move || {
            if run || private {
                let mut mode = out.metadata().map_err(file_error)?.permissions().mode();
                if run {
                    // For whoever may read it, as this device sets it.
                    mode |= (mode & 0o444) >> 2;
                }
                if private {
                    mode &= !0o077;
                }
                out.set_permissions(std::fs::Permissions::from_mode(mode))
                    .map_err(file_error)?;
            }
            out.set_modified(at_seconds(mtime)).map_err(file_error)
        })
        .await
    }
}

/// Whether the folder is a repository with a commit, whose branch can come
/// along.
pub(super) async fn has_history(folder: &Path) -> bool {
    aitvaras_chat::git::contents(folder) == Contents::Checkout && git::has_commit(folder).await
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_name_from_another_device_never_leaves_the_folder_or_enters_its_repository() {
        let root = Path::new("/project");
        assert_eq!(
            target(root, "a/.env").unwrap(),
            Path::new("/project/a/.env")
        );
        for bad in [
            "",
            "..",
            "../a",
            "a/../../b",
            "/etc/passwd",
            ".git/hooks/pre-commit",
            ".GIT/config",
            "a/.git/config",
            ".g\u{200c}it/config",
            "a\0b",
        ] {
            assert!(target(root, bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn links_and_gits_own_folder_stay_out_and_the_rest_comes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".git/hooks")).unwrap();
        std::fs::create_dir_all(dir.path().join("sub/.git")).unwrap();
        std::fs::write(dir.path().join(".git/hooks/post-checkout"), "x").unwrap();
        std::fs::write(dir.path().join("sub/.git/config"), "x").unwrap();
        std::fs::write(dir.path().join("sub/a.txt"), "a").unwrap();
        std::fs::write(dir.path().join(".env"), "KEY=1").unwrap();
        std::os::unix::fs::symlink("/", dir.path().join("root")).unwrap();
        let mut paths: Vec<_> = walk(dir.path())
            .unwrap()
            .into_iter()
            .map(|f| f.path)
            .collect();
        paths.sort();
        assert_eq!(paths, [".env", "sub/a.txt"]);
    }
}

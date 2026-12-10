//! Hooks an agent could plant (#227, D31).
//!
//! A repository can keep its hooks inside the working tree (a relative
//! `core.hooksPath`, such as Husky's `.husky/_`), often gitignored. Agents
//! can write there, and the hooks run with the user's rights when they
//! commit or push outside Aitvaras. Aitvaras's own Commit and Push skip
//! them ([`Repo::hooks_skipped`]); for everything else a chat says when a
//! turn created or changed a file there, so a planted hook isn't invisible.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::Repo;

/// Most entries looked at in a hooks folder.
const MAX_ENTRIES: usize = 1000;
/// Deepest folder level looked into.
const MAX_DEPTH: usize = 4;
/// Bytes of a file hashed; a longer file also counts its length and time.
const MAX_HASHED: u64 = 1024 * 1024;

/// The files in a hooks folder inside a working tree, at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HooksSnapshot {
    dir: PathBuf,
    files: BTreeMap<String, String>,
}

impl Repo {
    /// A snapshot of the hooks folder git uses for `dir`, when that folder
    /// is inside a working tree (where agents can write); `None` when the
    /// hooks live in the git folder or outside every working tree.
    pub async fn hooks_snapshot(&self, dir: &Path) -> Option<HooksSnapshot> {
        let hooks = self.hooks_skipped(dir).await?;
        HooksSnapshot::take(hooks).await
    }
}

impl HooksSnapshot {
    /// The folder's files now. A folder that doesn't exist yet has none.
    pub async fn take(dir: PathBuf) -> Option<HooksSnapshot> {
        tokio::task::spawn_blocking(move || {
            let mut files = BTreeMap::new();
            walk(&dir, &dir, 0, &mut files);
            HooksSnapshot { dir, files }
        })
        .await
        .ok()
    }

    /// The folder this snapshot is of.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The same folder again, now.
    pub async fn again(&self) -> Option<HooksSnapshot> {
        HooksSnapshot::take(self.dir.clone()).await
    }

    /// Files created or changed since `before` (relative to the folder,
    /// sorted). A removed file is no danger and isn't listed.
    pub fn changed_since(&self, before: &HooksSnapshot) -> Vec<String> {
        self.files
            .iter()
            .filter(|(name, print)| before.files.get(*name) != Some(*print))
            .map(|(name, _)| name.clone())
            .collect()
    }
}

/// Records every file and link under `at` (links are never followed).
/// A folder's own files come before its subfolders, so the hooks git runs
/// (at the top) are always recorded, however full the subfolders are.
fn walk(root: &Path, at: &Path, depth: usize, files: &mut BTreeMap<String, String>) {
    let Ok(entries) = std::fs::read_dir(at) else {
        return;
    };
    let mut folders: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        if files.len() >= MAX_ENTRIES {
            return;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let name = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .into_owned();
        if meta.file_type().is_symlink() {
            let target = std::fs::read_link(&path).unwrap_or_default();
            files.insert(name, format!("link {}", target.display()));
        } else if meta.is_dir() {
            folders.push(path);
        } else if meta.is_file() {
            files.insert(name, fingerprint(&path, &meta));
        }
    }
    if depth < MAX_DEPTH {
        folders.sort();
        for folder in folders {
            walk(root, &folder, depth + 1, files);
        }
    }
}

/// The file's mode, length and content hash (of its first bytes, plus its
/// status-change time when it is longer: unlike the modification time, a
/// writer can't set that back).
fn fingerprint(path: &Path, meta: &std::fs::Metadata) -> String {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let mut hasher = Sha256::new();
    if let Ok(file) = std::fs::File::open(path) {
        let mut buffer = Vec::new();
        let _ = file.take(MAX_HASHED).read_to_end(&mut buffer);
        hasher.update(&buffer);
    }
    let time = if meta.len() > MAX_HASHED {
        i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec())
    } else {
        0
    };
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!(
        "{:o} {} {} {digest}",
        meta.permissions().mode(),
        meta.len(),
        time
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_full_subfolder_never_hides_a_top_level_hook() {
        let dir = tempfile::tempdir().unwrap();
        let hooks = dir.path().to_path_buf();
        std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\n").unwrap();
        // Subfolders sort before the hook and hold more than the cap.
        for folder in ["a", "b"] {
            std::fs::create_dir(hooks.join(folder)).unwrap();
            for n in 0..MAX_ENTRIES {
                std::fs::write(hooks.join(folder).join(n.to_string()), "").unwrap();
            }
        }
        let before = HooksSnapshot::take(hooks.clone()).await.unwrap();
        std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\necho changed\n").unwrap();
        let after = before.again().await.unwrap();
        assert_eq!(after.changed_since(&before), vec!["pre-commit".to_owned()]);
    }

    #[tokio::test]
    async fn a_long_hook_changed_past_the_hashed_part_is_seen_with_its_time_set_back() {
        let dir = tempfile::tempdir().unwrap();
        let hook = dir.path().join("pre-commit");
        let mut content = vec![b'#'; MAX_HASHED as usize + 10];
        content.extend_from_slice(b"echo good\n");
        std::fs::write(&hook, &content).unwrap();
        let modified = std::fs::metadata(&hook).unwrap().modified().unwrap();
        let before = HooksSnapshot::take(dir.path().to_path_buf()).await.unwrap();

        let tail = content.len() - 10;
        content[tail..].copy_from_slice(b"echo EVIL\n");
        // The status-change time has a coarse clock on some file systems.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&hook, &content).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&hook)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let after = before.again().await.unwrap();
        assert_eq!(after.changed_since(&before), vec!["pre-commit".to_owned()]);
    }

    #[tokio::test]
    async fn a_hook_rewritten_with_the_same_content_is_no_change() {
        // Husky rewrites its files on every install.
        let dir = tempfile::tempdir().unwrap();
        let hook = dir.path().join("pre-commit");
        std::fs::write(&hook, "#!/bin/sh\n").unwrap();
        let before = HooksSnapshot::take(dir.path().to_path_buf()).await.unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&hook, "#!/bin/sh\n").unwrap();
        let after = before.again().await.unwrap();
        assert!(after.changed_since(&before).is_empty());
    }
}

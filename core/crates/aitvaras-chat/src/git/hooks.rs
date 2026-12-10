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
fn walk(root: &Path, at: &Path, depth: usize, files: &mut BTreeMap<String, String>) {
    let Ok(entries) = std::fs::read_dir(at) else {
        return;
    };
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
            if depth < MAX_DEPTH {
                walk(root, &path, depth + 1, files);
            }
        } else if meta.is_file() {
            files.insert(name, fingerprint(&path, &meta));
        }
    }
}

/// The file's mode, length and content hash (of its first bytes, plus its
/// time when it is longer).
fn fingerprint(path: &Path, meta: &std::fs::Metadata) -> String {
    use std::os::unix::fs::PermissionsExt;
    let mut hasher = Sha256::new();
    if let Ok(file) = std::fs::File::open(path) {
        let mut buffer = Vec::new();
        let _ = file.take(MAX_HASHED).read_to_end(&mut buffer);
        hasher.update(&buffer);
    }
    let time = if meta.len() > MAX_HASHED {
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos())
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

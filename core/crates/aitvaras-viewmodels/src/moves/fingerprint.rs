//! A linked folder's fingerprint (projects.md, "Moving a linked-folder
//! chat"): every path with its size and modification time, with no
//! built-in list of files to skip. Comparing two shows what the user's own
//! sync tool hasn't brought over yet.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Most entries a fingerprint holds; a bigger folder can't be compared.
pub(crate) const MAX_ENTRIES: usize = 200_000;
/// Paths a comparison lists at most; the counts cover the rest.
pub(crate) const MAX_LISTED: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entry {
    /// Relative to the folder, `/`-separated.
    pub path: String,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub mtime: i64,
}

/// How a linked folder differs between the source and the target.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct FolderDifferences {
    /// On both, with a different size or time.
    pub differ: u32,
    /// Only on the source.
    pub missing_on_target: u32,
    /// Only on the target.
    pub only_on_target: u32,
    /// The paths, at most [`MAX_LISTED`].
    pub paths: Vec<String>,
}

impl FolderDifferences {
    pub fn is_empty(&self) -> bool {
        self.differ == 0 && self.missing_on_target == 0 && self.only_on_target == 0
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum FingerprintError {
    #[error("The folder has more than {MAX_ENTRIES} files, too many to compare.")]
    TooBig,
    #[error("Can't read the folder: {0}")]
    Io(#[from] std::io::Error),
}

/// Walks `folder` (blocking). Symbolic links are listed, never followed.
pub(crate) fn fingerprint(folder: &Path) -> Result<Vec<Entry>, FingerprintError> {
    let mut entries = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let meta = entry.path().symlink_metadata()?;
            let path = entry.path();
            let Ok(relative) = path.strip_prefix(folder) else {
                continue;
            };
            let relative = relative
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            entries.push(Entry {
                path: relative,
                size: meta.len(),
                mtime,
            });
            if entries.len() > MAX_ENTRIES {
                return Err(FingerprintError::TooBig);
            }
        }
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

/// What differs between the source's and the target's folder.
pub(crate) fn compare(source: &[Entry], target: &[Entry]) -> FolderDifferences {
    let theirs: BTreeMap<&str, &Entry> = target.iter().map(|e| (e.path.as_str(), e)).collect();
    let mut comparison = FolderDifferences::default();
    let list = |path: &str, comparison: &mut FolderDifferences| {
        if comparison.paths.len() < MAX_LISTED {
            comparison.paths.push(path.to_owned());
        }
    };
    for entry in source {
        match theirs.get(entry.path.as_str()) {
            None => {
                comparison.missing_on_target += 1;
                list(&entry.path, &mut comparison);
            }
            Some(other) if other.size != entry.size || other.mtime != entry.mtime => {
                comparison.differ += 1;
                list(&entry.path, &mut comparison);
            }
            Some(_) => {}
        }
    }
    let ours: std::collections::BTreeSet<&str> = source.iter().map(|e| e.path.as_str()).collect();
    for entry in target {
        if !ours.contains(entry.path.as_str()) {
            comparison.only_on_target += 1;
            list(&entry.path, &mut comparison);
        }
    }
    comparison
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn entry(path: &str, size: u64, mtime: i64) -> Entry {
        Entry {
            path: path.into(),
            size,
            mtime,
        }
    }

    #[test]
    fn differences_are_counted_and_listed() {
        let source = [entry("a", 1, 1), entry("b", 2, 2), entry("c", 3, 3)];
        let target = [entry("a", 1, 1), entry("b", 2, 9), entry("d", 4, 4)];
        let found = compare(&source, &target);
        assert_eq!(
            (found.differ, found.missing_on_target, found.only_on_target),
            (1, 1, 1)
        );
        assert_eq!(found.paths, ["b", "c", "d"]);
        assert!(compare(&source, &source).is_empty());
    }

    #[test]
    fn nothing_is_skipped_and_links_are_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".git/x")).unwrap();
        std::fs::write(dir.path().join(".git/x/f"), "1").unwrap();
        std::fs::write(dir.path().join("node_modules"), "22").unwrap();
        std::os::unix::fs::symlink("/", dir.path().join("root")).unwrap();
        let paths: Vec<String> = fingerprint(dir.path())
            .unwrap()
            .into_iter()
            .map(|e| e.path)
            .collect();
        assert_eq!(paths, [".git/x/f", "node_modules", "root"]);
    }
}

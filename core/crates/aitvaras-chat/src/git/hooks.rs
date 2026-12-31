//! Hooks an agent could plant (#227, D31).
//!
//! Git hooks in project folders and worktrees can run with the user's
//! rights during a commit or push outside Aitvaras. Aitvaras skips hooks
//! in those folders and reports when a turn creates or changes one.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio::process::Command;

use super::{Repo, canonical, git_with_hooks};

/// The hooks decision made immediately before a commit or push.
#[derive(Debug)]
pub enum HookPolicy {
    Run(PathBuf),
    Skip(PathBuf),
    Unknown,
    Unverified,
}

impl HookPolicy {
    pub(super) fn command(&self, repo: &Repo, dir: &Path) -> Command {
        match self {
            Self::Run(path) => {
                let mut setting = std::ffi::OsString::from("core.hooksPath=");
                setting.push(path);
                let mut command = git_with_hooks(dir);
                // Use the verified location even if the config changes.
                command.arg("-c").arg(setting);
                command
            }
            Self::Skip(_) | Self::Unknown | Self::Unverified => repo.command(dir),
        }
    }
}

/// Most entries looked at in a hooks folder, besides git's own hooks.
const MAX_ENTRIES: usize = 1000;
/// Deepest folder level looked into.
const MAX_DEPTH: usize = 4;
/// Bytes of a file hashed; a longer file also counts its length and time.
const MAX_HASHED: u64 = 1024 * 1024;

/// The files in a hooks folder an agent can write, at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HooksSnapshot {
    dir: PathBuf,
    files: BTreeMap<String, String>,
}

impl Repo {
    /// Classifies the configured folder against all worktrees of this
    /// repository and the registered folders on this device. A missing
    /// list of registered folders means the store couldn't be read.
    pub async fn hooks_policy(&self, registered: Option<&[PathBuf]>) -> HookPolicy {
        let Some(registered) = registered else {
            return HookPolicy::Unknown;
        };
        let mut command = git_with_hooks(self.top());
        command.args(["rev-parse", "--git-path", "hooks"]);
        if super::disclaimed(&mut command).is_err() {
            return HookPolicy::Unknown;
        }
        let Ok(out) = command.output().await else {
            return HookPolicy::Unknown;
        };
        let Some(path) = out.stdout.strip_suffix(b"\n").filter(|p| !p.is_empty()) else {
            return HookPolicy::Unknown;
        };
        if !out.status.success() {
            return HookPolicy::Unknown;
        }
        let path = self.top().join(OsStr::from_bytes(path));
        let Ok(trees) = self.worktrees().await else {
            return HookPolicy::Unknown;
        };
        let Some(main) = trees.first() else {
            return HookPolicy::Unknown;
        };
        let main_checkout = (main.path.join(".git") == self.common()).then(|| main.path.clone());
        let roots: Vec<_> = registered
            .iter()
            .cloned()
            .chain(trees.into_iter().map(|tree| tree.path))
            .chain([self.top().to_path_buf()])
            .collect();
        tokio::task::spawn_blocking(move || classify_hooks(path, &roots, main_checkout.as_deref()))
            .await
            .unwrap_or(HookPolicy::Unknown)
    }
}

fn classify_hooks(path: PathBuf, roots: &[PathBuf], main_checkout: Option<&Path>) -> HookPolicy {
    let resolved = aitvaras_sandbox::real_path(&path);
    let protected_checkout = main_checkout.filter(|checkout| {
        let hooks = checkout.join(".git/hooks");
        path.starts_with(&hooks)
            && resolved
                .as_ref()
                .is_some_and(|path| path.starts_with(&hooks))
    });
    // When `..` is involved, verify and pin the resolved location
    // instead of treating the literal prefix as a directory ancestor.
    let use_prefix = resolved.is_none() || !path.components().any(|c| c == Component::ParentDir);
    if roots.iter().any(|root| {
        let real_root = canonical(root);
        // A launch in a containing project may miss this nested
        // repository when the sandbox discovers protected paths.
        if protected_checkout == Some(real_root.as_path()) {
            return false;
        }
        (use_prefix && (path.starts_with(root) || path.starts_with(&real_root)))
            || resolved.as_ref().is_some_and(|p| p.starts_with(&real_root))
    }) {
        return HookPolicy::Skip(path);
    }
    let Some(resolved) = resolved else {
        return HookPolicy::Unverified;
    };
    // A symlink can send Git through an agent-writable path even when
    // its current target and the hooks directory are both trusted.
    if GIT_HOOKS.iter().any(|name| {
        std::fs::symlink_metadata(resolved.join(name)).is_ok_and(|meta| meta.is_symlink())
    }) {
        return HookPolicy::Unverified;
    }
    HookPolicy::Run(resolved)
}

impl HooksSnapshot {
    /// The folder's files now. A folder that doesn't exist yet has none.
    pub async fn take(dir: PathBuf) -> Option<HooksSnapshot> {
        tokio::task::spawn_blocking(move || {
            let mut files = BTreeMap::new();
            record_all(&dir, &mut files);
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

/// The hooks git runs (`githooks(5)`), always recorded first and outside
/// the entry cap, so no number of other files can hide them.
const GIT_HOOKS: &[&str] = &[
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-receive",
    "update",
    "proc-receive",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "pre-auto-gc",
    "post-rewrite",
    "sendemail-validate",
    "fsmonitor-watchman",
    "p4-changelist",
    "p4-prepare-changelist",
    "p4-post-changelist",
    "p4-pre-submit",
    "post-index-change",
];

/// Records git's own hooks, then every other file and link under the
/// folder up to the cap (links are never followed).
fn record_all(root: &Path, files: &mut BTreeMap<String, String>) {
    for hook in GIT_HOOKS {
        record(root, &root.join(hook), files);
    }
    let mut seen = 0;
    walk(root, root, 0, &mut seen, files);
}

/// Records one file or link; folders and anything else are skipped.
/// Returns the entry's metadata.
fn record(
    root: &Path,
    path: &Path,
    files: &mut BTreeMap<String, String>,
) -> Option<std::fs::Metadata> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let name = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned();
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(path).unwrap_or_default();
        files.insert(name, format!("link {}", target.display()));
    } else if meta.is_file() {
        files.insert(name, fingerprint(path, &meta));
    }
    Some(meta)
}

/// Records the entries under `at`, a folder's own before its subfolders.
/// Every entry, folders included, counts toward the cap, so a deep tree of
/// empty folders can't make a snapshot slow.
fn walk(
    root: &Path,
    at: &Path,
    depth: usize,
    seen: &mut usize,
    files: &mut BTreeMap<String, String>,
) {
    let Ok(entries) = std::fs::read_dir(at) else {
        return;
    };
    let mut folders: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        if *seen >= MAX_ENTRIES {
            return;
        }
        *seen += 1;
        let path = entry.path();
        if let Some(meta) = record(root, &path, files)
            && meta.is_dir()
        {
            folders.push(path);
        }
    }
    if depth < MAX_DEPTH {
        folders.sort();
        for folder in folders {
            walk(root, &folder, depth + 1, seen, files);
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

    /// A hooks folder in another project counts as that project's under
    /// either of its paths (#389).
    #[cfg(target_os = "macos")]
    #[test]
    fn a_hooks_folder_below_the_data_volume_is_its_projects() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().canonicalize().unwrap();
        let hooks = project.join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        let on_data =
            |path: &Path| Path::new("/System/Volumes/Data").join(path.strip_prefix("/").unwrap());
        for root in [project.clone(), on_data(&project)] {
            for path in [hooks.clone(), on_data(&hooks)] {
                let policy = classify_hooks(path.clone(), std::slice::from_ref(&root), None);
                assert!(
                    matches!(policy, HookPolicy::Skip(_)),
                    "{path:?} in {root:?}: {policy:?}"
                );
            }
        }
    }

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
    async fn a_flood_of_files_beside_them_never_hides_gits_own_hooks() {
        let dir = tempfile::tempdir().unwrap();
        let hooks = dir.path().to_path_buf();
        std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\n").unwrap();
        for n in 0..MAX_ENTRIES + 500 {
            std::fs::write(hooks.join(format!("junk-{n}")), "").unwrap();
        }
        let before = HooksSnapshot::take(hooks.clone()).await.unwrap();
        std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\necho changed\n").unwrap();
        let after = before.again().await.unwrap();
        assert_eq!(after.changed_since(&before), vec!["pre-commit".to_owned()]);
    }

    #[test]
    fn folders_count_toward_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..MAX_ENTRIES + 100 {
            std::fs::create_dir(dir.path().join(format!("d{n:05}"))).unwrap();
        }
        // A file in the last folder lies past the cap.
        std::fs::write(dir.path().join(format!("d{:05}/x", MAX_ENTRIES + 99)), "").unwrap();
        let mut files = BTreeMap::new();
        record_all(dir.path(), &mut files);
        assert!(files.is_empty(), "{files:?}");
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

//! Worktrees: list, add, remove, and the `.worktreeinclude` copy.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use tokio::io::AsyncWriteExt;

use super::{GitError, Repo, canonical, failed, output, run};

/// One entry of `git worktree list`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeEntry {
    pub path: PathBuf,
    /// `None` for a worktree without a commit checked out yet.
    pub head: Option<String>,
    /// The branch checked out, without `refs/heads/`; `None` when detached.
    pub branch: Option<String>,
    /// git itself says the worktree's folder is gone.
    pub prunable: bool,
}

/// At most this many ignored files are copied into a new worktree.
pub const MAX_INCLUDED_FILES: usize = 2_000;

/// What `.worktreeinclude` brought into a new worktree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Included {
    /// Files copied, relative to the checkout.
    pub copied: Vec<String>,
    /// Files left out: symbolic links, anything that isn't a regular file,
    /// and what is past [`MAX_INCLUDED_FILES`].
    pub skipped: Vec<String>,
}

fn parse_list(text: &[u8]) -> Vec<WorktreeEntry> {
    let mut entries = Vec::new();
    let mut current: Option<WorktreeEntry> = None;
    for field in text.split(|byte| *byte == 0) {
        if field.is_empty() {
            entries.extend(current.take());
            continue;
        }
        let mut parts = field.splitn(2, |byte| *byte == b' ');
        let key = parts.next().unwrap_or_default();
        let value = parts.next().unwrap_or_default();
        match key {
            b"worktree" => {
                entries.extend(current.take());
                current = Some(WorktreeEntry {
                    path: canonical(Path::new(OsStr::from_bytes(value))),
                    head: None,
                    branch: None,
                    prunable: false,
                });
            }
            b"HEAD" => {
                if let Some(entry) = current.as_mut() {
                    entry.head = Some(String::from_utf8_lossy(value).into_owned())
                        .filter(|h| !h.bytes().all(|b| b == b'0'));
                }
            }
            b"branch" => {
                if let Some(entry) = current.as_mut() {
                    let name = value.strip_prefix(b"refs/heads/").unwrap_or(value);
                    entry.branch = Some(String::from_utf8_lossy(name).into_owned());
                }
            }
            b"prunable" => {
                if let Some(entry) = current.as_mut() {
                    entry.prunable = true;
                }
            }
            _ => {}
        }
    }
    entries.extend(current);
    entries
}

impl Repo {
    /// Every worktree of the repository, the main checkout first.
    pub async fn worktrees(&self) -> Result<Vec<WorktreeEntry>, GitError> {
        let mut command = self.command(self.top());
        command.args(["worktree", "list", "--porcelain", "-z"]);
        let out = output(command, "worktree list").await?;
        if !out.status.success() {
            return Err(failed("worktree list", &out));
        }
        let mut entries = parse_list(&out.stdout);
        // A folder deleted by hand is gone even before git notices.
        for entry in &mut entries {
            if !entry.prunable && !entry.path.is_dir() {
                entry.prunable = true;
            }
        }
        Ok(entries)
    }

    /// Adds a worktree at `path` on a new branch `branch` started at
    /// `base` (a commit). Refuses when the branch already exists or `path`
    /// isn't free.
    pub async fn add_worktree(
        &self,
        path: &Path,
        branch: &str,
        base: &str,
    ) -> Result<(), GitError> {
        super::check_branch_name(self, branch).await?;
        if self
            .commit_of(self.main_checkout(), &format!("refs/heads/{branch}"))
            .await
            .is_some()
        {
            return Err(GitError::Refused(format!(
                "The branch {branch} already exists."
            )));
        }
        let base = self
            .commit_of(self.main_checkout(), base)
            .await
            .ok_or_else(|| GitError::Refused("The starting commit isn't there.".into()))?;
        prepare_folder(path).await?;
        let mut command = self.command(self.main_checkout());
        command
            .args(["worktree", "add", "-q", "--no-track", "-b", branch])
            .arg(path)
            .arg(&base);
        run(command, "worktree add").await?;
        Ok(())
    }

    /// Adds a worktree at `path` for the existing branch `branch` ("Recreate
    /// from branch", and a Move into a busy checkout).
    pub async fn add_worktree_for(&self, path: &Path, branch: &str) -> Result<(), GitError> {
        super::check_branch_name(self, branch).await?;
        if self
            .commit_of(self.main_checkout(), &format!("refs/heads/{branch}"))
            .await
            .is_none()
        {
            return Err(GitError::Refused(format!(
                "The branch {branch} isn't there any more."
            )));
        }
        // A gone worktree git still lists for this branch keeps it checked
        // out; forget only that one.
        for entry in self.worktrees().await? {
            if entry.prunable && entry.branch.as_deref() == Some(branch) {
                self.forget_missing(&entry.path).await;
            }
        }
        prepare_folder(path).await?;
        let mut command = self.command(self.main_checkout());
        command
            .args(["worktree", "add", "-q"])
            .arg(path)
            .arg(branch);
        run(command, "worktree add").await?;
        Ok(())
    }

    /// Removes the worktree at `path`; its branch stays. Without `force`
    /// git refuses a worktree with changes or untracked files; the caller
    /// asks the user before forcing.
    pub async fn remove_worktree(&self, path: &Path, force: bool) -> Result<(), GitError> {
        let mut command = self.command(self.main_checkout());
        command.args(["worktree", "remove"]);
        if force {
            command.arg("--force");
        }
        command.arg(path);
        run(command, "worktree remove").await?;
        Ok(())
    }

    /// Deletes a branch Aitvaras just made, only while it still points at
    /// `base` (so no commit on it is ever lost).
    pub async fn delete_new_branch(&self, branch: &str, base: &str) -> Result<(), GitError> {
        super::check_branch_name(self, branch).await?;
        let name = format!("refs/heads/{branch}");
        let mut command = self.command(self.main_checkout());
        command.args(["update-ref", "-d", &name, base]);
        run(command, "update-ref").await?;
        Ok(())
    }

    /// Makes git forget the worktree at `path` when its folder is gone.
    /// Only that one: other worktrees whose folders are missing right now
    /// (the user's own, on a volume not mounted) stay listed.
    pub async fn forget_missing(&self, path: &Path) {
        if std::fs::symlink_metadata(path).is_ok() {
            return;
        }
        let mut command = self.command(self.main_checkout());
        command.args(["worktree", "remove", "--force"]).arg(path);
        let _ = run(command, "worktree remove").await;
    }

    /// Ignored files and folders in the worktree at `dir` that exist
    /// nowhere else: removing the worktree would delete them, and neither a
    /// commit nor a Move carries them. A file with the same bytes at the
    /// same place in the main checkout (a `.worktreeinclude` copy) doesn't
    /// count; an ignored folder always does. At most `limit` are returned.
    pub async fn ignored_of_its_own(
        &self,
        dir: &Path,
        limit: usize,
    ) -> Result<Vec<String>, GitError> {
        let listed = self
            .read(
                dir,
                &[
                    "ls-files",
                    "--others",
                    "--ignored",
                    "--exclude-standard",
                    "--directory",
                    "-z",
                ],
                "ls-files",
            )
            .await?;
        let checkout = self.main_checkout();
        let mut own = Vec::new();
        for name in listed.split('\0').filter(|n| !n.is_empty()) {
            if own.len() >= limit {
                break;
            }
            let copy = !name.ends_with('/')
                && checkout != dir
                && same_file(&dir.join(name), &checkout.join(name));
            if !copy {
                own.push(name.to_owned());
            }
        }
        Ok(own)
    }

    /// Copies the ignored files `.worktreeinclude` in the main checkout
    /// lists (`.gitignore` syntax; only files that match a pattern *and*
    /// are ignored) into the worktree at `into`. Symbolic links are never
    /// followed or copied: one could point at a file the sandbox keeps
    /// from the agent. A listed file that doesn't exist is no error.
    pub async fn copy_included(&self, into: &Path) -> Result<Included, GitError> {
        let from = self.main_checkout().to_path_buf();
        let include = from.join(".worktreeinclude");
        match tokio::fs::symlink_metadata(&include).await {
            Ok(meta) if meta.is_file() => {}
            _ => return Ok(Included::default()),
        }
        // Untracked files matching the patterns…
        let mut command = self.command(&from);
        command
            .args(["ls-files", "-z", "--others", "--ignored", "--exclude-from"])
            .arg(&include);
        let matching = run(command, "ls-files").await?;
        let matching: Vec<&str> = matching.split('\0').filter(|p| !p.is_empty()).collect();
        if matching.is_empty() {
            return Ok(Included::default());
        }
        // …that the repository ignores.
        let mut command = self.command(&from);
        command
            .args(["check-ignore", "-z", "--stdin"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = super::disclaimed(&mut command)
            .and_then(|()| command.spawn())
            .map_err(|e| GitError::Failed {
                command: "check-ignore".into(),
                message: e.to_string(),
            })?;
        if let Some(mut stdin) = child.stdin.take() {
            let input = matching.join("\0") + "\0";
            stdin
                .write_all(input.as_bytes())
                .await
                .map_err(|e| GitError::Failed {
                    command: "check-ignore".into(),
                    message: e.to_string(),
                })?;
        }
        let checked = child
            .wait_with_output()
            .await
            .map_err(|e| GitError::Failed {
                command: "check-ignore".into(),
                message: e.to_string(),
            })?;
        // Exit 1: none of them is ignored.
        if !checked.status.success() && checked.status.code() != Some(1) {
            return Err(failed("check-ignore", &checked));
        }
        let ignored = String::from_utf8_lossy(&checked.stdout).into_owned();
        let mut included = Included::default();
        for relative in ignored.split('\0').filter(|p| !p.is_empty()) {
            if super::literal(relative).is_err() {
                continue;
            }
            if included.copied.len() >= MAX_INCLUDED_FILES {
                included.skipped.push(relative.to_owned());
                continue;
            }
            let source = from.join(relative);
            if !regular_file_inside(&from, &source) {
                included.skipped.push(relative.to_owned());
                continue;
            }
            let target = into.join(relative);
            if let Some(parent) = target.parent()
                && !real_folder_inside(into, parent).await
            {
                included.skipped.push(relative.to_owned());
                continue;
            }
            match tokio::fs::symlink_metadata(&target).await {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ => {
                    included.skipped.push(relative.to_owned());
                    continue;
                }
            }
            match tokio::fs::copy(&source, &target).await {
                Ok(_) => included.copied.push(relative.to_owned()),
                Err(_) => included.skipped.push(relative.to_owned()),
            }
        }
        Ok(included)
    }
}

/// The folder for a new worktree: its parent is created, the folder itself
/// must not exist (or be empty).
/// Whether `a` and `b` are regular files (never links) with the same bytes.
/// Files over 64 MiB never count as the same.
fn same_file(a: &Path, b: &Path) -> bool {
    const MAX: u64 = 64 * 1024 * 1024;
    let regular = |p: &Path| {
        std::fs::symlink_metadata(p)
            .ok()
            .filter(|m| m.is_file() && m.len() <= MAX)
            .map(|m| m.len())
    };
    match (regular(a), regular(b)) {
        (Some(x), Some(y)) if x == y => {
            matches!((std::fs::read(a), std::fs::read(b)), (Ok(x), Ok(y)) if x == y)
        }
        _ => false,
    }
}

async fn prepare_folder(path: &Path) -> Result<(), GitError> {
    if !path.is_absolute() {
        return Err(GitError::Refused(
            "A worktree needs an absolute path.".into(),
        ));
    }
    match std::fs::read_dir(path) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(GitError::Refused(format!(
                    "{} already has files in it.",
                    path.display()
                )));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(GitError::Refused(format!("{}: {e}", path.display()))),
    }
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| GitError::Refused(format!("Can't create {}: {e}", parent.display())))?;
    }
    Ok(())
}

/// `path` is a regular file (no symbolic link anywhere on the way) inside
/// `root`.
fn regular_file_inside(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let mut at = root.to_path_buf();
    let components: Vec<_> = relative.components().collect();
    for (i, component) in components.iter().enumerate() {
        at.push(component);
        let Ok(meta) = std::fs::symlink_metadata(&at) else {
            return false;
        };
        let last = i + 1 == components.len();
        if meta.file_type().is_symlink() || (last && !meta.is_file()) || (!last && !meta.is_dir()) {
            return false;
        }
    }
    true
}

/// Creates `folder` below `root` where needed; refuses symbolic links on
/// the way, so a copy never lands outside the worktree.
async fn real_folder_inside(root: &Path, folder: &Path) -> bool {
    let Ok(relative) = folder.strip_prefix(root) else {
        return false;
    };
    let mut at = root.to_path_buf();
    for component in relative.components() {
        at.push(component);
        match tokio::fs::symlink_metadata(&at).await {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            Ok(_) => return false,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if tokio::fs::create_dir(&at).await.is_err() {
                    return false;
                }
            }
            Err(_) => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_list_porcelain_parses() {
        let text = "worktree /nonexistent/a\0HEAD 1111111111111111111111111111111111111111\0branch refs/heads/main\0\0\
                    worktree /nonexistent/b\0HEAD 2222222222222222222222222222222222222222\0detached\0prunable gitdir file points to non-existent location\0\0";
        let entries = parse_list(text.as_bytes());
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].branch.as_deref(), Some("main"));
        assert!(!entries[0].prunable);
        assert_eq!(entries[1].branch, None);
        assert!(entries[1].prunable);
    }

    #[allow(clippy::unwrap_used)]
    #[test]
    fn symbolic_links_are_never_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a"), "x").unwrap();
        std::fs::create_dir(root.join("d")).unwrap();
        std::os::unix::fs::symlink(root.join("a"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(root.join("d"), root.join("dlink")).unwrap();
        std::fs::write(root.join("d/b"), "x").unwrap();
        assert!(regular_file_inside(root, &root.join("a")));
        assert!(regular_file_inside(root, &root.join("d/b")));
        assert!(!regular_file_inside(root, &root.join("link")));
        assert!(!regular_file_inside(root, &root.join("dlink/b")));
        assert!(!regular_file_inside(root, &root.join("d")));
        assert!(!regular_file_inside(root, Path::new("/etc/hosts")));
    }
}

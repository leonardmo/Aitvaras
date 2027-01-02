//! Git for chats (chat.md, "Git, worktrees, forge").
//!
//! Every git command Aitvaras runs for a repository goes through
//! [`Git::open`], which hands out a [`Repo`] only while it holds that
//! repository's lock. The lock is keyed by the repository's common git
//! folder, so the main checkout and all its worktrees share one lock and
//! parallel chats never race on `index.lock` or a ref.
//!
//! Commands never prompt, never use an fsmonitor, and run without the
//! repository's hooks, except Commit and Push, which run the user's own
//! hooks as `git` would, but only from where agents can't write them: the
//! default hooks folder (read-only in the sandbox, D31) or a verified
//! folder outside agent-writable project folders and worktrees.

mod address;
mod changes;
mod clone;
mod fetch;
mod forge;
mod hooks;
mod push;
mod worktree;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use aitvaras_sandbox::disclaim::{Environment, disclaim};
use aitvaras_sandbox::spawn::default_signals;
use tokio::process::Command;
use tokio::sync::OwnedMutexGuard;

pub use address::RepoAddress;
pub use changes::{
    BranchState, ChangedFile, FileChange, MAX_DIFF_BYTES, Status, check_branch_name,
};
pub use clone::{
    CloneError, Contents, Staging, contents, foreign_repository, may_read, origin,
    repository_around,
};
pub use fetch::{Fetched, Import, Moved, fetch};
pub use forge::{Forge, ForgeKind, PullRequest};
pub use hooks::{HookPolicy, HooksSnapshot};
pub use push::{Push, Runs};
pub use worktree::{Included, MAX_INCLUDED_FILES, WorktreeEntry};

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("git isn't installed on this device")]
    Missing,
    /// Aitvaras refuses: the message says why, for the user.
    #[error("{0}")]
    Refused(String),
    #[error("git {command} failed: {message}")]
    Failed { command: String, message: String },
}

/// Hands out locked repositories. One per core.
#[derive(Debug, Default)]
pub struct Git {
    locks: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
}

/// A repository while its lock is held. Dropping it releases the lock.
#[derive(Debug)]
pub struct Repo {
    /// The top folder of the checkout `open` was given (a worktree's own
    /// folder for a worktree).
    top: PathBuf,
    /// The common git folder, shared by the main checkout and its
    /// worktrees: the lock's key.
    common: PathBuf,
    _guard: OwnedMutexGuard<()>,
}

impl Git {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Locks the repository `folder` is in and returns it. Waits while
    /// another git command for the same repository runs.
    ///
    /// Finding the repository is the one command that runs before the
    /// lock: `rev-parse` only reads and takes no git lock.
    pub async fn open(&self, folder: &Path) -> Result<Repo, GitError> {
        let mut command = command(folder);
        command.args([
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ]);
        let found = run(command, "rev-parse")
            .await
            .map_err(|error| match error {
                GitError::Missing => GitError::Missing,
                _ => GitError::Refused(format!("{} isn't in a git repository.", folder.display())),
            })?;
        let mut lines = found.lines();
        let (Some(top), Some(common)) = (lines.next(), lines.next()) else {
            return Err(GitError::Refused(format!(
                "{} isn't in a git checkout.",
                folder.display()
            )));
        };
        let top = canonical(Path::new(top));
        let common = canonical(Path::new(common));
        let lock = {
            let mut locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(locks.entry(common.clone()).or_default())
        };
        let guard = lock.lock_owned().await;
        Ok(Repo {
            top,
            common,
            _guard: guard,
        })
    }

    /// The same, for the main checkout of a repository whose top folder is
    /// `folder`: refuses a folder inside a repository or a worktree.
    pub async fn open_main(&self, folder: &Path) -> Result<Repo, GitError> {
        let repo = self.open(folder).await?;
        if repo.top != canonical(folder) {
            return Err(GitError::Refused(
                "The project's folder is inside a repository, not its top folder.".into(),
            ));
        }
        if repo.common != repo.top.join(".git") {
            return Err(GitError::Refused(
                "The project's folder is a worktree of another checkout, not a main checkout."
                    .into(),
            ));
        }
        Ok(repo)
    }
}

impl Repo {
    pub fn top(&self) -> &Path {
        &self.top
    }

    /// The common git folder (the main checkout's `.git`).
    pub fn common(&self) -> &Path {
        &self.common
    }

    /// The main checkout's folder.
    pub fn main_checkout(&self) -> &Path {
        self.common.parent().unwrap_or(&self.common)
    }

    /// A git command in `dir`, which must belong to this repository.
    fn command(&self, dir: &Path) -> Command {
        command(dir)
    }

    async fn read(&self, dir: &Path, args: &[&str], what: &str) -> Result<String, GitError> {
        let mut command = self.command(dir);
        command.args(args);
        run(command, what).await
    }

    async fn succeeds(&self, dir: &Path, args: &[&str]) -> bool {
        let mut command = self.command(dir);
        command.args(args);
        ok(command).await
    }

    /// The commit `rev` names, if it names one.
    pub async fn commit_of(&self, dir: &Path, rev: &str) -> Option<String> {
        if rev.starts_with('-') {
            return None;
        }
        let mut command = self.command(dir);
        // A missing object isn't fetched: the repository's settings say from
        // where, and with which program.
        command.env("GIT_NO_LAZY_FETCH", "1").args([
            "rev-parse",
            "--verify",
            "-q",
            &format!("{rev}^{{commit}}"),
        ]);
        run(command, "rev-parse")
            .await
            .ok()
            .filter(|oid| object_id(oid))
    }

    /// The branch checked out in `dir`, or `None` for a detached HEAD.
    pub async fn branch(&self, dir: &Path) -> Option<String> {
        self.read(
            dir,
            &["symbolic-ref", "--short", "-q", "HEAD"],
            "symbolic-ref",
        )
        .await
        .ok()
        .filter(|b| !b.is_empty())
    }
}

/// Git's variables that belong to one repository (`git rev-parse
/// --local-env-vars`): inherited, they would point a command at another
/// one, or change what this one seems to hold. The `GIT_CONFIG…` ones are
/// the user's own settings and stay.
const OF_ONE_REPOSITORY: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_SHALLOW_FILE",
    "GIT_GRAFT_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
];

/// `command` (git, or a `gh` or `glab` that runs it) without [`OF_ONE_REPOSITORY`].
fn in_its_folder(command: &mut Command) -> &mut Command {
    for name in OF_ONE_REPOSITORY {
        command.env_remove(name);
    }
    command
}

/// A git command with Aitvaras's fixed options: no hooks, no fsmonitor, no
/// prompts, and nothing from the environment that points git elsewhere.
/// Moves run theirs from here too, so the two can't drift apart (#228).
pub fn command(dir: &Path) -> Command {
    let mut command = git_with_hooks(dir);
    command.args(["-c", "core.hooksPath=/dev/null"]);
    command
}

/// The same with the repository's own hooks: for Commit and Push, which
/// run them as `git` would.
fn git_with_hooks(dir: &Path) -> Command {
    let mut command = Command::new("git");
    in_its_folder(&mut command)
        .current_dir(dir)
        .args(["-c", "core.fsmonitor=false", "-c", "core.quotePath=false"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .env_remove("GIT_EXTERNAL_DIFF")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    command
}

async fn run(command: Command, what: &str) -> Result<String, GitError> {
    answer(what, &output(command, what).await?)
}

fn answer(what: &str, output: &std::process::Output) -> Result<String, GitError> {
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_owned())
    } else {
        Err(failed(what, output))
    }
}

async fn output(mut command: Command, what: &str) -> Result<std::process::Output, GitError> {
    disclaimed(&mut command).map_err(|error| not_started(what, &error))?;
    command
        .output()
        .await
        .map_err(|error| not_started(what, &error))
}

/// Git (or a `gh` or `glab`) without Aitvaras's macOS privacy grants and with
/// no signal ignored or blocked, right before it starts: a hook, a filter or
/// a credential helper is somebody else's code.
pub fn disclaimed(command: &mut Command) -> std::io::Result<()> {
    default_signals(command.as_std_mut());
    disclaim(command.as_std_mut(), Environment::Inherited)
}

fn not_started(what: &str, error: &std::io::Error) -> GitError {
    if error.kind() == std::io::ErrorKind::NotFound {
        GitError::Missing
    } else {
        GitError::Failed {
            command: what.to_owned(),
            message: error.to_string(),
        }
    }
}

fn failed(what: &str, output: &std::process::Output) -> GitError {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let message = stderr
        .lines()
        .chain(stdout.lines())
        .filter(|line| !line.trim().is_empty())
        .take(6)
        .collect::<Vec<_>>()
        .join(" ");
    GitError::Failed {
        command: what.to_owned(),
        message,
    }
}

async fn ok(mut command: Command) -> bool {
    command.stdout(std::process::Stdio::null());
    ok_with_output(command).await
}

/// [`ok`] for a command whose output goes where the caller set it.
async fn ok_with_output(mut command: Command) -> bool {
    command.stderr(std::process::Stdio::null());
    if disclaimed(&mut command).is_err() {
        return false;
    }
    command.status().await.is_ok_and(|s| s.success())
}

fn object_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The path the sandbox's rules know `path` by, or the path itself when it
/// doesn't exist. Whether agents could write something is judged by it, so
/// it must be the sandbox's own function (#389).
pub fn canonical(path: &Path) -> PathBuf {
    aitvaras_sandbox::real_path(path).unwrap_or_else(|| path.to_path_buf())
}

/// A pathspec that matches exactly `path` (relative to the checkout),
/// without globbing. Refuses absolute paths and `..`.
fn literal(path: &str) -> Result<String, GitError> {
    let bad = path.is_empty()
        || path.starts_with('/')
        || path.contains('\0')
        || Path::new(path)
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)));
    if bad {
        return Err(GitError::Refused(format!(
            "{path:?} isn't a file in the checkout."
        )));
    }
    Ok(format!(":(literal){path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Attack: what git starts acts as Aitvaras, on the ways to start it that
    /// `tests/git.rs` doesn't reach.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn every_way_to_start_git_leaves_the_grants_behind() {
        use aitvaras_sandbox::spawn::{WAITING_SCRIPT, waiting_shares_our_grants};
        use std::os::unix::fs::PermissionsExt as _;
        for way in ["clone", "input", "quiet"] {
            let dir = tempfile::tempdir().unwrap();
            let git = dir.path().join("git");
            std::fs::write(&git, format!("#!/bin/sh\n{WAITING_SCRIPT}")).unwrap();
            std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
            let command = Command::new(&git);
            let look = std::thread::spawn(move || waiting_shares_our_grants(&git));
            match way {
                "clone" => drop(clone::run_whole(command, way).await.unwrap()),
                "input" => fetch::with_input(command, String::new()).await.unwrap(),
                _ => assert!(ok(command).await),
            }
            assert!(!look.join().unwrap(), "{way}");
        }
    }

    /// Git itself lists the variables that belong to one repository. The
    /// `GIT_CONFIG…` ones are the user's own settings, like `~/.gitconfig`,
    /// and stay; Aitvaras's `-c` options win over them.
    #[test]
    fn no_variable_of_another_repository_is_passed_on() {
        let out = std::process::Command::new("git")
            .args(["rev-parse", "--local-env-vars"])
            .output()
            .unwrap();
        let command = command(Path::new("/"));
        let removed: Vec<_> = command
            .as_std()
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect();
        for name in String::from_utf8(out.stdout).unwrap().lines() {
            if !name.starts_with("GIT_CONFIG") {
                assert!(removed.iter().any(|r| r == name), "{name}");
            }
        }
    }

    #[test]
    fn literal_pathspecs_stay_in_the_checkout() {
        assert_eq!(
            literal("src/a*.rs").ok().as_deref(),
            Some(":(literal)src/a*.rs")
        );
        for bad in ["", "/etc/passwd", "../x", "a/../../x", "./a", "a\0b"] {
            assert!(literal(bad).is_err(), "{bad:?}");
        }
    }
}

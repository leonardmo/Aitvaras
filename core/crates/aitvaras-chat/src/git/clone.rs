//! Getting a repository onto this device (projects.md, "The code on each
//! device").
//!
//! The one place that runs git against another computer to clone. It works
//! in a hidden folder beside the target and moves it into place at the end,
//! so the target is either empty or complete, and a file that is there or
//! appears meanwhile is never touched.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use super::{GitError, RepoAddress, canonical, command, run};

/// How long the server may take to say whether this device may read.
const PROBE: Duration = Duration::from_secs(60);
/// Finder's own file, which doesn't make a folder count as used.
const FINDER: &str = ".DS_Store";

/// Why the code couldn't be fetched. No text holds a password.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CloneError {
    /// The server wants a sign-in this device doesn't have, or doesn't
    /// show this device the repository.
    #[error("the server doesn't let this device read the repository")]
    NoAccess,
    /// This device never connected to that server over ssh.
    #[error("this device doesn't know the server's key yet")]
    UnknownServer,
    #[error("the server can't be reached, or the connection broke off")]
    Unreachable,
    #[error("there isn't enough space on this device")]
    NoSpace,
    #[error("git isn't installed on this device")]
    NoGit,
    /// The folder isn't empty.
    #[error("there are other files in the folder")]
    Files,
    #[error("{0}")]
    Other(String),
}

impl From<GitError> for CloneError {
    fn from(error: GitError) -> Self {
        match error {
            GitError::Missing => CloneError::NoGit,
            GitError::Refused(why) => CloneError::Other(why),
            GitError::Failed { message, .. } => classify(&message),
        }
    }
}

/// What git's own words (in English, see [`command`]) mean.
fn classify(stderr: &str) -> CloneError {
    let text = stderr.to_lowercase();
    let says = |parts: &[&str]| parts.iter().any(|part| text.contains(part));
    if says(&["no space left on device", "disk quota exceeded"]) {
        CloneError::NoSpace
    } else if says(&["host key verification failed"]) {
        CloneError::UnknownServer
    } else if says(&[
        "could not resolve host",
        "couldn't connect to server",
        "failed to connect",
        "connection refused",
        "connection timed out",
        "operation timed out",
        "connection reset",
        "connection closed",
        "network is unreachable",
        "no route to host",
        "early eof",
        "rpc failed",
        "transfer closed",
        "operation too slow",
        "unexpected disconnect",
        "empty reply from server",
        "remote end hung up",
    ]) {
        CloneError::Unreachable
    } else if says(&[
        "could not read username",
        "could not read password",
        "authentication failed",
        "permission denied (",
        "access denied",
        "repository not found",
        "returned error: 401",
        "returned error: 403",
        "returned error: 404",
        "could not read from remote repository",
    ]) || (text.contains("repository '") && text.contains("' not found"))
    {
        CloneError::NoAccess
    } else {
        CloneError::Other(tidy(stderr))
    }
}

/// Git's words for the user: one line, and no user name or password from an
/// address in them (the user's own settings may put one there).
fn tidy(text: &str) -> String {
    let words = text.split_whitespace().map(|word| {
        let mut rest = word;
        let mut out = String::new();
        while let Some(at) = rest.find("://") {
            let (before, after) = rest.split_at(at + 3);
            out.push_str(before);
            let end = after.find('/').unwrap_or(after.len());
            let host = after[..end].rfind('@').map_or(0, |at| at + 1);
            rest = &after[host..];
            if rest.is_empty() {
                break;
            }
            // Past the host, so the loop goes on.
            let host_end = rest.find('/').unwrap_or(rest.len());
            out.push_str(&rest[..host_end]);
            rest = &rest[host_end..];
        }
        out.push_str(rest);
        out
    });
    let line = words.collect::<Vec<_>>().join(" ");
    line.chars().filter(|c| !c.is_control()).take(300).collect()
}

/// A git command that talks to `address`. It runs in the root folder, so no
/// repository's settings count, only the user's own; never asks anybody;
/// uses only transports that fetch; and gives up on a dead connection.
pub(super) async fn towards(address: &RepoAddress) -> Command {
    let root = Path::new("/");
    let mut custom = command(root);
    custom.args(["config", "--get", "core.sshCommand"]);
    let custom = run(custom, "config").await.is_ok_and(|c| !c.is_empty())
        || ["GIT_SSH_COMMAND", "GIT_SSH"]
            .iter()
            .any(|name| std::env::var_os(name).is_some());
    let mut command = command(root);
    command
        .env("GIT_ALLOW_PROTOCOL", address.transports())
        .env("GIT_PROTOCOL_FROM_USER", "0")
        .env("GCM_INTERACTIVE", "never")
        .args(["-c", "http.followRedirects=initial"])
        // A server may pack for minutes and only sends a few bytes to say
        // that it's alive.
        .args(["-c", "http.lowSpeedLimit=1"])
        .args(["-c", "http.lowSpeedTime=600"])
        .args(["-c", "submodule.recurse=false"]);
    if !custom {
        command.env(
            "GIT_SSH_COMMAND",
            "ssh -o BatchMode=yes -o ConnectTimeout=30 -o ServerAliveInterval=15",
        );
    }
    command
}

/// Runs it so that its end is the end of the helpers git starts, too: they
/// hold the connection, and would go on alone when this is dropped.
pub(super) async fn run_whole(mut command: Command, what: &str) -> Result<String, GitError> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    command.process_group(0);
    let child = super::disclaimed(&mut command)
        .and_then(|()| command.spawn())
        .map_err(|error| super::not_started(what, &error))?;
    #[cfg(unix)]
    let id = child.id();
    let mut output = std::pin::pin!(child.wait_with_output());
    // Dropped before the child, whose ID is its group's until then.
    #[cfg(unix)]
    let mut group = Group(id);
    let output = output
        .as_mut()
        .await
        .map_err(|error| super::not_started(what, &error))?;
    #[cfg(unix)]
    {
        group.0 = None;
    }
    super::answer(what, &output)
}

/// Ends every process of the group when it's dropped.
#[cfg(unix)]
struct Group(Option<u32>);

#[cfg(unix)]
impl Drop for Group {
    fn drop(&mut self) {
        use rustix::process::{Pid, Signal, kill_process_group};
        let id = self.0.and_then(|id| i32::try_from(id).ok());
        if let Some(group) = id.and_then(Pid::from_raw) {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }
}

/// Whether this device may read the repository at `address` now.
pub async fn may_read(address: &RepoAddress) -> Result<(), CloneError> {
    let mut command = towards(address).await;
    command.args(["ls-remote", "-q", "--", address.as_str(), "HEAD"]);
    match tokio::time::timeout(PROBE, run_whole(command, "ls-remote")).await {
        Ok(answer) => Ok(answer.map(drop)?),
        Err(_) => Err(CloneError::Unreachable),
    }
}

/// The address `folder`'s repository fetches from, as its own settings have
/// it (not with the user's `insteadOf`, which may add a password).
pub async fn origin(folder: &Path) -> Option<RepoAddress> {
    let mut command = command(folder);
    command.args(["config", "--local", "--get", "remote.origin.url"]);
    let address = run(command, "config").await.ok()?;
    RepoAddress::parse(&address)
}

/// What a project's folder holds, without running git.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Contents {
    /// Not there, or nothing in it.
    Empty,
    /// The top of a git checkout.
    Checkout,
    /// Files, but no repository of their own.
    Files,
    /// It's there and can't be read.
    Unreadable,
}

pub fn contents(folder: &Path) -> Contents {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Contents::Empty,
        Err(_) => return Contents::Unreadable,
    };
    let mut found = Contents::Empty;
    for entry in entries {
        let Ok(entry) = entry else {
            return Contents::Unreadable;
        };
        let name = entry.file_name();
        if name == ".git" {
            return Contents::Checkout;
        }
        if name != FINDER {
            found = Contents::Files;
        }
    }
    found
}

/// The checkout around `folder`, when the folder isn't one itself.
pub fn repository_around(folder: &Path) -> Option<PathBuf> {
    let folder = canonical(folder);
    if folder.join(".git").exists() {
        return None;
    }
    let around = folder.ancestors().skip(1);
    around
        .into_iter()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

/// The same, if that repository doesn't track the folder: then it isn't the
/// project's, but one the folder only happens to lie in.
pub async fn foreign_repository(folder: &Path) -> Option<PathBuf> {
    let around = repository_around(folder)?;
    let mut command = command(folder);
    command.args(["ls-files", "-z", "--", "."]);
    match run(command, "ls-files").await {
        Ok(tracked) if tracked.is_empty() => Some(around),
        _ => None,
    }
}

/// A folder beside the target where the code arrives. Dropped before
/// [`Staging::settle`], it takes everything back.
#[derive(Debug)]
pub struct Staging {
    /// The target with links resolved.
    target: PathBuf,
    path: PathBuf,
}

impl Staging {
    /// For code that goes to `folder`, which has to be empty or missing.
    /// `id` names the download: what one that was interrupted left behind
    /// goes first.
    pub async fn new(folder: &Path, id: uuid::Uuid) -> Result<Self, CloneError> {
        if !folder.is_absolute() {
            return Err(CloneError::Other("The folder needs a full path.".into()));
        }
        match contents(folder) {
            Contents::Empty => {}
            Contents::Unreadable => {
                return Err(CloneError::Other("The folder can't be read.".into()));
            }
            _ => return Err(CloneError::Files),
        }
        let target = canonical(folder);
        let parent = target
            .parent()
            .ok_or_else(|| CloneError::Other("Choose a folder inside this one.".into()))?
            .to_path_buf();
        let path = parent.join(format!(".aitvaras-download-{id}"));
        let staging = Staging { target, path };
        let at = staging.path.clone();
        tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&parent)?;
            // Never through a link somebody put there.
            match std::fs::symlink_metadata(&at) {
                Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&at)?,
                Ok(_) => std::fs::remove_file(&at)?,
                Err(_) => {}
            }
            std::fs::create_dir(&at)
        })
        .await
        .map_err(|_| CloneError::Other("The download was interrupted.".into()))?
        .map_err(|error| match error.kind() {
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => CloneError::Other(
                "Aitvaras can't write beside the project's folder, where the code arrives \
                 first. Choose a folder inside this one, or one of your own."
                    .into(),
            ),
            _ => io(error),
        })?;
        Ok(staging)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Fetches the repository at `address` with this device's own login.
    /// Nothing the repository brings runs or changes a setting: git takes
    /// over neither hooks nor settings, and submodules stay out.
    pub async fn clone_from(&self, address: &RepoAddress) -> Result<(), CloneError> {
        let mut command = towards(address).await;
        command
            .args(["clone", "-q", "--no-recurse-submodules", "--origin=origin"])
            .args(["--", address.as_str()])
            .arg(&self.path);
        Ok(run_whole(command, "clone").await.map(drop)?)
    }

    /// Lets the repository fetch from `address` from now on.
    pub async fn set_origin(&self, address: &RepoAddress) -> Result<(), CloneError> {
        let mut command = command(&self.path);
        command.args(["remote", "add", "--", "origin", address.as_str()]);
        Ok(run(command, "remote").await.map(drop)?)
    }

    /// Puts what arrived into the target, all at once. A target that got
    /// files meanwhile stays as it is.
    pub async fn settle(self) -> Result<(), CloneError> {
        tokio::task::spawn_blocking(move || {
            if contents(&self.target) != Contents::Empty {
                return Err(CloneError::Files);
            }
            if let Ok(meta) = std::fs::metadata(&self.target) {
                let _ = std::fs::set_permissions(&self.path, meta.permissions());
                let _ = std::fs::remove_file(self.target.join(FINDER));
            }
            // Only ever replaces an empty folder; the system checks it.
            std::fs::rename(&self.path, &self.target).map_err(|error| match error.kind() {
                ErrorKind::DirectoryNotEmpty | ErrorKind::AlreadyExists => CloneError::Files,
                ErrorKind::ResourceBusy | ErrorKind::CrossesDevices => CloneError::Other(
                    "The folder is a disk of its own. Choose a folder inside it.".into(),
                ),
                _ => io(error),
            })
        })
        .await
        .map_err(|_| CloneError::Other("The download was interrupted.".into()))?
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        // Tried again briefly: a git that was just killed may have written
        // until now. Not later, when the next download uses the same name.
        for _ in 0..10 {
            match std::fs::remove_dir_all(&self.path) {
                Ok(()) => return,
                // Gone already after `settle`.
                Err(error) if error.kind() == ErrorKind::NotFound => return,
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }
}

fn io(error: std::io::Error) -> CloneError {
    match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => CloneError::NoSpace,
        _ => CloneError::Other(format!("The folder can't be written: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gits_words_become_a_reason() {
        for (stderr, means) in [
            (
                "fatal: could not read Username for 'https://git.example.com': terminal prompts disabled",
                CloneError::NoAccess,
            ),
            (
                "remote: Repository not found. fatal: repository 'https://git.example.com/x/' not found",
                CloneError::NoAccess,
            ),
            (
                "git@git.example.com: Permission denied (publickey). fatal: Could not read from remote repository.",
                CloneError::NoAccess,
            ),
            (
                "Host key verification failed. fatal: Could not read from remote repository.",
                CloneError::UnknownServer,
            ),
            (
                "ssh: connect to host git.example.com port 22: Connection refused fatal: Could not read from remote repository.",
                CloneError::Unreachable,
            ),
            (
                "fatal: unable to access 'https://git.example.com/x/': Could not resolve host: git.example.com",
                CloneError::Unreachable,
            ),
            (
                "error: RPC failed; curl 18 transfer closed with outstanding read data remaining",
                CloneError::Unreachable,
            ),
            (
                "error: copy-fd: write returned: No space left on device fatal: cannot copy",
                CloneError::NoSpace,
            ),
            (
                "fatal: write error: No space left on device fatal: fetch-pack: invalid index-pack output",
                CloneError::NoSpace,
            ),
        ] {
            assert_eq!(classify(stderr), means, "{stderr}");
        }
    }

    #[test]
    fn a_password_in_gits_words_is_not_shown() {
        for (given, shown) in [
            (
                "fatal: odd thing at 'https://alex:s3cret@git.example.com/x/' today",
                "fatal: odd thing at 'https://git.example.com/x/' today",
            ),
            (
                "https://s3cret@a.example/x,https://b:s3cret@b.example",
                "https://a.example/x,https://b.example",
            ),
            ("odd://", "odd://"),
            ("no address\n\tat all", "no address at all"),
        ] {
            assert_eq!(classify(given), CloneError::Other(shown.into()));
        }
    }

    #[tokio::test]
    async fn code_lands_whole_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("site");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join(FINDER), "").unwrap();
        let id = uuid::Uuid::nil();

        // Interrupted: nothing stays.
        let staging = Staging::new(&folder, id).await.unwrap();
        std::fs::write(staging.path().join("half"), "").unwrap();
        drop(staging);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        // Killed: the next one clears what it left.
        let staging = Staging::new(&folder, id).await.unwrap();
        std::fs::write(staging.path().join("half"), "").unwrap();
        std::mem::forget(staging);
        let staging = Staging::new(&folder, id).await.unwrap();
        assert!(!staging.path().join("half").exists());

        // A file that came meanwhile wins.
        std::fs::write(staging.path().join("index.html"), "theirs").unwrap();
        std::fs::write(folder.join("index.html"), "mine").unwrap();
        assert_eq!(staging.settle().await, Err(CloneError::Files));
        let kept = std::fs::read_to_string(folder.join("index.html")).unwrap();
        assert_eq!(kept, "mine");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(
            Staging::new(&folder, id).await.err(),
            Some(CloneError::Files)
        );

        std::fs::remove_file(folder.join("index.html")).unwrap();
        let staging = Staging::new(&folder, id).await.unwrap();
        std::fs::write(staging.path().join("index.html"), "theirs").unwrap();
        staging.settle().await.unwrap();
        let arrived = std::fs::read_to_string(folder.join("index.html")).unwrap();
        assert_eq!(arrived, "theirs");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn a_link_where_the_code_would_arrive_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("mine"), "").unwrap();
        let id = uuid::Uuid::nil();
        let at = dir.path().join(format!(".aitvaras-download-{id}"));
        std::os::unix::fs::symlink(&other, &at).unwrap();
        let staging = Staging::new(&dir.path().join("site"), id).await.unwrap();
        assert!(!staging.path().is_symlink());
        drop(staging);
        assert!(other.join("mine").exists());
    }

    #[test]
    fn a_repository_around_the_folder_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let outer = canonical(dir.path()).join("outer");
        let inner = outer.join("a/b");
        std::fs::create_dir_all(&inner).unwrap();
        assert_eq!(repository_around(&inner), None);
        std::fs::create_dir(outer.join(".git")).unwrap();
        assert_eq!(repository_around(&inner), Some(outer.clone()));
        assert_eq!(repository_around(&outer), None);
        std::fs::create_dir(inner.join(".git")).unwrap();
        assert_eq!(repository_around(&inner), None);
    }
}

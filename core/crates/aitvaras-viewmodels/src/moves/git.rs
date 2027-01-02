//! A git project's files for a Move (projects.md, "Moving a git chat").
//!
//! The source packs its branch and, when there is uncommitted work, one
//! WIP commit on top (untracked files included, ignored ones left out)
//! into a bundle with exactly one ref. The source's own index, working
//! tree and refs stay as they are. The target checks the bundle's ref,
//! fetches it with object checks on (a tree entry like `..` or `.git` is
//! refused), and only once the Move is committed checks the branch out and
//! uncommits the WIP commit again.
//!
//! Every command runs without the repository's hooks and never prompts.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use aitvaras_chat::git::{
    CloneError, Contents, RepoAddress, Staging, command as git, contents, origin,
};
use tokio::process::Command;

/// The ref a bundle carries: `refs/aitvaras/moves/<move>`.
pub(crate) fn bundle_ref(id: &uuid::Uuid) -> String {
    format!("refs/aitvaras/moves/{id}")
}

/// Where the target keeps a received branch until the Move commits.
pub(crate) fn incoming_ref(id: &uuid::Uuid) -> String {
    format!("refs/aitvaras/incoming/{id}")
}

/// Message of the WIP commit, so it reads clearly if it ever shows up.
const WIP_MESSAGE: &str = "Aitvaras: uncommitted work that moved with a chat";

/// Ignored files listed in the catch-up at most.
pub(crate) const MAX_LEFT_OUT: usize = 50;

#[derive(Debug, thiserror::Error)]
pub(crate) enum GitError {
    #[error("git isn't installed on this device")]
    Missing,
    #[error("{0}")]
    Refused(String),
    #[error("git {command} failed: {message}")]
    Failed { command: String, message: String },
}

/// What the source packed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Packed {
    /// The branch the chat worked on (a made-up one for a detached HEAD).
    pub branch: String,
    /// The bundle's one commit: the WIP commit, or HEAD without one.
    pub tip: String,
    pub wip: bool,
    /// Whether the target needs a Git bundle to obtain `tip`.
    pub has_bundle: bool,
    /// `origin`, without any user name or password in it.
    pub remote: Option<String>,
    /// Ignored files and folders that stay behind, at most
    /// [`MAX_LEFT_OUT`], and how many there are.
    pub left_out: Vec<String>,
    pub left_out_count: usize,
}

/// A target folder as git sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Folder {
    /// Not there, or empty: a clone (or the bundle) goes there.
    Empty,
    /// The top of a repository; `clean` without changes or untracked files.
    Repo { clean: bool },
    /// Something else: files, or a folder inside a repository.
    Other,
}

/// Runs it as the chats' git runs ([`aitvaras_chat::git::disclaimed`]).
async fn output(command: &mut Command) -> std::io::Result<std::process::Output> {
    aitvaras_chat::git::disclaimed(command)?;
    command.output().await
}

async fn run(mut command: Command, what: &str) -> Result<String, GitError> {
    let output = output(&mut command).await.map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            GitError::Missing
        } else {
            GitError::Failed {
                command: what.to_owned(),
                message: error.to_string(),
            }
        }
    })?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_owned())
    } else {
        let message = String::from_utf8_lossy(&output.stderr)
            .lines()
            .filter(|line| !line.trim().is_empty())
            .take(3)
            .collect::<Vec<_>>()
            .join(" ");
        Err(GitError::Failed {
            command: what.to_owned(),
            message,
        })
    }
}

/// What a command that worked printed, as it is.
async fn answer(mut command: Command) -> Option<Vec<u8>> {
    let output = output(&mut command).await.ok()?;
    output.status.success().then_some(output.stdout)
}

async fn ok(command: Command) -> bool {
    let mut command = command;
    command
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    output(&mut command).await.is_ok_and(|o| o.status.success())
}

/// The repository's top folder, if `folder` is in one.
async fn top(folder: &Path) -> Option<PathBuf> {
    let mut command = git(folder);
    command.args(["rev-parse", "--show-toplevel"]);
    run(command, "rev-parse").await.ok().map(PathBuf::from)
}

pub(super) fn same(a: &Path, b: &Path) -> bool {
    let real = aitvaras_sandbox::real_path;
    real(a).is_some_and(|a| real(b) == Some(a))
}

/// Bound the wire reply and the number of ancestry checks a peer can request.
const MAX_HAVE: usize = 32;

fn object_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Puts back the links the checked-out commit has and `folder` lacks: a
/// copy of a folder's files leaves links out, and without this every tracked
/// one would count as deleted. Nothing that is there is replaced.
pub(crate) async fn restore_links(folder: &Path) {
    let mut command = git(folder);
    command.args(["ls-files", "-s", "-z"]);
    let Some(listed) = answer(command).await else {
        return;
    };
    let missing: Vec<PathBuf> = listed
        .split(|byte| *byte == 0)
        .filter(|entry| entry.starts_with(b"120000 "))
        .filter_map(|entry| {
            let tab = entry.iter().position(|byte| *byte == b'\t')?;
            Some(path_of(&entry[tab + 1..]))
        })
        .filter(|path| folder.join(path).symlink_metadata().is_err())
        .collect();
    for some in missing.chunks(200) {
        let mut command = git(folder);
        command.args(["checkout-index", "--"]).args(some);
        let _ = ok(command).await;
    }
}

/// Whether the repository in `folder` has a commit checked out.
pub(crate) async fn has_commit(folder: &Path) -> bool {
    let mut command = git(folder);
    command.args(["rev-parse", "--verify", "-q", "HEAD^{commit}"]);
    ok(command).await
}

async fn has_full_history(folder: &Path) -> bool {
    let mut command = git(folder);
    command.args(["rev-parse", "--is-shallow-repository"]);
    if !run(command, "rev-parse").await.is_ok_and(|s| s == "false") {
        return false;
    }
    let mut command = git(folder);
    command.args([
        "config",
        "--name-only",
        "--get-regexp",
        r"^(extensions\.partialclone|remote\..*\.promisor)$",
    ]);
    !ok(command).await
}

/// Advertise the current checkout and recent refs. Shallow and partial
/// clones cannot promise to have every object reachable from a ref.
pub(crate) async fn have(folder: &Path) -> Vec<String> {
    if !has_full_history(folder).await {
        return Vec::new();
    }
    let mut command = git(folder);
    command.args(["rev-parse", "--verify", "HEAD"]);
    let head = run(command, "rev-parse").await.unwrap_or_default();
    let mut command = git(folder);
    command
        .args([
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(objectname)",
        ])
        .arg(format!("--count={MAX_HAVE}"))
        .args(["refs/heads", "refs/remotes"]);
    let refs = run(command, "for-each-ref").await.unwrap_or_default();
    let mut seen = BTreeSet::new();
    std::iter::once(head.as_str())
        .chain(refs.lines())
        .filter(|tip| object_id(tip) && seen.insert(*tip))
        .take(MAX_HAVE)
        .map(str::to_owned)
        .collect()
}

async fn shared_bases(folder: &Path, tip: &str, have: &[String]) -> BTreeSet<String> {
    let mut bases = BTreeSet::new();
    for candidate in have.iter().take(MAX_HAVE).filter(|oid| object_id(oid)) {
        let mut command = git(folder);
        command.args(["merge-base", "--all", tip, candidate]);
        let Ok(common) = run(command, "merge-base").await else {
            // The target may have refs that the source has never seen.
            continue;
        };
        bases.extend(common.lines().map(str::to_owned));
        if bases.contains(tip) {
            break;
        }
    }
    bases
}

/// The commit and branch `folder` has checked out. It must be its
/// repository's top folder and have at least one commit.
async fn checked_out(folder: &Path, id: &uuid::Uuid) -> Result<(String, String), GitError> {
    match top(folder).await {
        Some(top) if same(&top, folder) => {}
        Some(_) => {
            return Err(GitError::Refused(
                "The project's folder is inside a repository, not its top folder.".into(),
            ));
        }
        None => {
            return Err(GitError::Refused(
                "The project's folder isn't a git repository.".into(),
            ));
        }
    }
    let mut command = git(folder);
    command.args(["rev-parse", "--verify", "-q", "HEAD^{commit}"]);
    let head = run(command, "rev-parse")
        .await
        .map_err(|_| GitError::Refused("The repository has no commit yet.".into()))?;
    let mut command = git(folder);
    command.args(["symbolic-ref", "--short", "-q", "HEAD"]);
    let branch = match run(command, "symbolic-ref").await {
        Ok(branch) if !branch.is_empty() => branch,
        _ => format!("aitvaras/moved-{}", &id.simple().to_string()[..8]),
    };
    Ok((head, branch))
}

/// Writes `tip`, without what `bases` has, into `bundle` as its one ref.
async fn write_bundle(
    folder: &Path,
    id: &uuid::Uuid,
    bundle: &Path,
    tip: &str,
    bases: &BTreeSet<String>,
) -> Result<(), GitError> {
    let name = bundle_ref(id);
    let mut command = git(folder);
    command.args(["update-ref", &name, tip]);
    run(command, "update-ref").await?;
    let mut command = git(folder);
    command
        .args(["bundle", "create", "-q"])
        .arg(bundle)
        .arg(&name)
        .args(bases.iter().map(|base| format!("^{base}")));
    let created = run(command, "bundle create").await;
    let mut command = git(folder);
    command.args(["update-ref", "-d", &name]);
    let _ = run(command, "update-ref").await;
    created.map(drop)
}

/// Packs the branch as it is committed, for a device that has nothing of
/// it yet. Returns the branch and its commit.
pub(crate) async fn pack_head(
    folder: &Path,
    id: &uuid::Uuid,
    bundle: &Path,
) -> Result<(String, String), GitError> {
    let (head, branch) = checked_out(folder, id).await?;
    if !has_full_history(folder).await {
        return Err(GitError::Refused(
            "The repository here doesn't have its full history.".into(),
        ));
    }
    write_bundle(folder, id, bundle, &head, &BTreeSet::new()).await?;
    Ok((branch, head))
}

/// Packs the source's branch into `bundle`. The project's folder must be
/// its repository's top folder and have at least one commit.
pub(crate) async fn pack(
    folder: &Path,
    id: &uuid::Uuid,
    bundle: &Path,
    scratch: &Path,
    have: &[String],
) -> Result<Packed, GitError> {
    let (head, branch) = checked_out(folder, id).await?;

    // Uncommitted work, untracked files included, through a scratch index
    // so the user's own index stays as it is.
    tokio::fs::create_dir_all(scratch)
        .await
        .map_err(|e| GitError::Refused(format!("Can't prepare the Move: {e}")))?;
    let index = scratch.join("index");
    let with_index = |args: &[&str]| {
        let mut command = git(folder);
        command.env("GIT_INDEX_FILE", &index).args(args);
        command
    };
    run(with_index(&["read-tree", "HEAD"]), "read-tree").await?;
    run(with_index(&["add", "-A", "--", "."]), "add").await?;
    let tree = run(with_index(&["write-tree"]), "write-tree").await?;
    let _ = tokio::fs::remove_file(&index).await;
    let mut command = git(folder);
    command.args(["rev-parse", "HEAD^{tree}"]);
    let head_tree = run(command, "rev-parse").await?;
    let wip = tree != head_tree;
    let tip = if wip {
        let mut command = git(folder);
        command
            .args(["commit-tree", &tree, "-p", &head, "-m", WIP_MESSAGE])
            .env("GIT_AUTHOR_NAME", "Aitvaras")
            .env("GIT_AUTHOR_EMAIL", "aitvaras@aitvaras.invalid")
            .env("GIT_COMMITTER_NAME", "Aitvaras")
            .env("GIT_COMMITTER_EMAIL", "aitvaras@aitvaras.invalid");
        run(command, "commit-tree").await?
    } else {
        head.clone()
    };

    let bases = shared_bases(folder, &tip, have).await;
    let has_bundle = !bases.contains(&tip);
    if has_bundle {
        write_bundle(folder, id, bundle, &tip, &bases).await?;
    }

    let remote = origin(folder).await.map(|address| address.to_string());

    let mut command = git(folder);
    command.args([
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "-z",
    ]);
    let ignored = run(command, "ls-files").await.unwrap_or_default();
    let all: Vec<&str> = ignored.split('\0').filter(|p| !p.is_empty()).collect();
    Ok(Packed {
        branch,
        tip,
        wip,
        has_bundle,
        remote,
        left_out: all
            .iter()
            .take(MAX_LEFT_OUT)
            .map(|p| (*p).to_owned())
            .collect(),
        left_out_count: all.len(),
    })
}

/// How a target folder looks to git.
pub(crate) async fn inspect(folder: &Path) -> Folder {
    match contents(folder) {
        Contents::Empty => return Folder::Empty,
        Contents::Unreadable => return Folder::Other,
        Contents::Checkout | Contents::Files => {}
    }
    match top(folder).await {
        Some(top) if same(&top, folder) => {
            let mut command = git(folder);
            command.args(["status", "--porcelain", "--untracked-files=all"]);
            let clean = run(command, "status").await.is_ok_and(|s| s.is_empty());
            Folder::Repo { clean }
        }
        _ => Folder::Other,
    }
}

/// Whether the checkout may take an incoming branch: a clean one, or with
/// `busy` (another chat works in it, so the branch goes to a worktree of
/// its own) any repository top. Fetching only adds a ref and objects.
async fn takes_branch(folder: &Path, busy: bool) -> bool {
    match inspect(folder).await {
        Folder::Repo { clean } => clean || busy,
        _ => false,
    }
}

/// Stages a tip already present in the checkout, without any bundle.
pub(crate) async fn receive_existing(
    folder: &Path,
    id: &uuid::Uuid,
    tip: &str,
    busy: bool,
) -> Result<(), GitError> {
    if !object_id(tip) || !takes_branch(folder, busy).await || !has_full_history(folder).await {
        return Err(GitError::Refused(
            "The advertised checkout changed during the Move.".into(),
        ));
    }
    let mut command = git(folder);
    command.args(["rev-parse", "--verify", &format!("{tip}^{{commit}}")]);
    if !run(command, "rev-parse").await.is_ok_and(|oid| oid == tip) {
        return Err(GitError::Refused(
            "The advertised commit is missing from this checkout.".into(),
        ));
    }
    let mut command = git(folder);
    command
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(["rev-list", "--objects", "--missing=error", tip]);
    if !ok(command).await {
        return Err(GitError::Refused(
            "The advertised branch has missing objects.".into(),
        ));
    }
    let mut command = git(folder);
    command.args(["update-ref", &incoming_ref(id), tip]);
    run(command, "update-ref").await?;
    Ok(())
}

/// Why an empty folder doesn't take a Move now.
pub(crate) const WORKS_THERE: &str =
    "A chat is working in the project's empty folder there. Try again when it's done.";

fn refused(error: CloneError) -> GitError {
    GitError::Refused(error.to_string())
}

/// The bundle must carry exactly the ref and commit that were offered.
async fn check_bundle(id: &uuid::Uuid, bundle: &Path, tip: &str) -> Result<(), GitError> {
    let mut command = git(bundle.parent().unwrap_or(Path::new("/")));
    command.args(["bundle", "list-heads"]).arg(bundle);
    let heads = run(command, "bundle list-heads").await?;
    let expected = format!("{tip} {}", bundle_ref(id));
    if heads.lines().map(str::trim).collect::<Vec<_>>() != [expected.as_str()] {
        return Err(GitError::Refused(
            "The branch that arrived isn't the one offered.".into(),
        ));
    }
    Ok(())
}

/// Takes the bundle's objects in, each one checked: an older git doesn't
/// check them when it fetches from a bundle, whatever its settings say.
async fn take_objects(folder: &Path, bundle: &Path) -> Result<(), GitError> {
    let at = bundle.to_owned();
    let pack = tokio::task::spawn_blocking(move || {
        use std::io::{BufRead as _, Seek as _};
        let mut lines = std::io::BufReader::new(std::fs::File::open(at)?);
        // The pack comes after the header's empty line.
        let (mut start, mut line) = (0, Vec::new());
        loop {
            line.clear();
            let read = lines.read_until(b'\n', &mut line)?;
            start += read as u64;
            if read == 0 || line == b"\n" {
                break;
            }
        }
        let mut pack = lines.into_inner();
        pack.seek(std::io::SeekFrom::Start(start))?;
        Ok::<_, std::io::Error>(pack)
    });
    let pack = match pack.await {
        Ok(Ok(pack)) => pack,
        _ => {
            return Err(GitError::Refused(
                "The branch that arrived can't be read.".into(),
            ));
        }
    };
    let mut command = git(folder);
    command
        .args(["index-pack", "--stdin", "--fix-thin", "--strict"])
        .stdin(pack);
    run(command, "index-pack").await.map(drop)
}

/// Fetches the bundle's one ref into [`incoming_ref`], checking every
/// object.
async fn fetch_bundle(folder: &Path, id: &uuid::Uuid, bundle: &Path) -> Result<(), GitError> {
    take_objects(folder, bundle).await?;
    let mut command = git(folder);
    command
        .args([
            "-c",
            "transfer.fsckObjects=true",
            "-c",
            "fetch.fsckObjects=true",
            "fetch",
            "-q",
            "--no-tags",
            "--no-write-fetch-head",
        ])
        .arg(bundle)
        .arg(format!("{}:{}", bundle_ref(id), incoming_ref(id)));
    run(command, "fetch").await.map(drop)
}

/// Makes a repository of the empty `folder` with the bundle's branch in
/// [`incoming_ref`].
pub(crate) async fn receive_into(
    folder: &Path,
    id: &uuid::Uuid,
    bundle: &Path,
    tip: &str,
) -> Result<(), GitError> {
    check_bundle(id, bundle, tip).await?;
    let mut command = git(folder);
    command.args(["init", "-q"]);
    run(command, "init").await?;
    fetch_bundle(folder, id, bundle).await
}

/// The target's half before the Move commits: makes sure there is a
/// repository (a clone from `remote` with this device's own login, or a new
/// one for the bundle) and fetches the bundle's one ref into
/// [`incoming_ref`], checking every object. Returns whether it created the
/// repository, so a dropped Move can take it away again.
pub(crate) async fn receive(
    folder: &Path,
    id: &uuid::Uuid,
    bundle: &Path,
    tip: &str,
    remote: Option<&str>,
    busy: bool,
    in_use: impl Future<Output = bool>,
) -> Result<bool, GitError> {
    check_bundle(id, bundle, tip).await?;
    let created = match inspect(folder).await {
        Folder::Repo { clean: true } => false,
        Folder::Repo { clean: false } if busy => false,
        Folder::Repo { clean: false } => {
            return Err(GitError::Refused(
                "The project's folder here has changes of its own. Commit or stash them first."
                    .into(),
            ));
        }
        Folder::Other => {
            return Err(GitError::Refused(
                "The project's folder here isn't the top of a git repository.".into(),
            ));
        }
        Folder::Empty => {
            // All at once at the end, so nothing half done stays here.
            let staging = Staging::new(folder, *id).await.map_err(refused)?;
            match remote.and_then(RepoAddress::parse) {
                Some(remote) => staging.clone_from(&remote).await.map_err(|error| {
                    GitError::Refused(format!(
                        "Couldn't clone the repository here with this device's own login: {error}"
                    ))
                })?,
                None => {
                    let mut command = git(staging.path());
                    command.args(["init", "-q"]);
                    run(command, "init").await?;
                }
            }
            // The folder is replaced, and what the Move wrote goes again if
            // it fails.
            if in_use.await {
                return Err(GitError::Refused(WORKS_THERE.into()));
            }
            // Before it is in place, so the app's end in between loses nothing.
            mark_made(staging.path(), id).await?;
            staging.settle().await.map_err(refused)?;
            true
        }
    };
    if let Err(error) = fetch_bundle(folder, id, bundle).await {
        drop_received(folder, id).await;
        return Err(error);
    }
    Ok(created)
}

/// In the `.git` of a repository that a Move made: which Move, and how the
/// repository was then ([`own_parts`]). A clone that somebody put in its
/// place has none.
const MADE: &str = "aitvaras-move";

/// What people change in a repository without touching a file or a commit:
/// branches, tags, settings, hooks and its own ignore list. Remote branches
/// don't count: fetching isn't work.
async fn own_parts(folder: &Path) -> Option<String> {
    let mut command = git(folder);
    command.args(["for-each-ref", "--format=%(objectname) %(refname)"]);
    let refs = answer(command).await?;
    let mut parts = Vec::new();
    for line in refs.split(|byte| *byte == b'\n') {
        let name = line.splitn(2, |byte| *byte == b' ').nth(1).unwrap_or(b"");
        if !name.starts_with(b"refs/remotes/") && !name.starts_with(b"refs/aitvaras/") {
            parts.extend_from_slice(line);
            parts.push(b'\n');
        }
    }
    let repository = folder.join(".git");
    let files = tokio::task::spawn_blocking(move || {
        let mut files = vec![repository.join("config")];
        for name in ["hooks", "info"] {
            match std::fs::read_dir(repository.join(name)) {
                Ok(entries) => {
                    for entry in entries {
                        files.push(entry?.path());
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        files.sort();
        for file in files {
            let name = file.strip_prefix(&repository).unwrap_or(&file);
            parts.extend_from_slice(name.as_os_str().as_encoded_bytes());
            parts.push(0);
            // A link or a folder somebody put there has no content here.
            match std::fs::symlink_metadata(&file)?.is_file() {
                true => {
                    parts.extend_from_slice(super::sha256_hex(&std::fs::read(&file)?).as_bytes())
                }
                false => parts.extend_from_slice(b"other"),
            }
            parts.push(b'\n');
        }
        Ok::<_, std::io::Error>(super::sha256_hex(&parts))
    });
    files.await.ok()?.ok()
}

/// Notes in the repository at `folder` that the Move `id` made it.
async fn mark_made(folder: &Path, id: &uuid::Uuid) -> Result<(), GitError> {
    let parts = own_parts(folder)
        .await
        .ok_or_else(|| GitError::Refused("The new repository can't be read.".into()))?;
    tokio::fs::write(folder.join(".git").join(MADE), format!("{id}\n{parts}\n"))
        .await
        .map_err(|error| GitError::Refused(format!("Can't write the repository: {error}")))
}

/// How the repository was when the Move `id` made it; `None` if another or
/// nobody's Move did.
async fn made_as(folder: &Path, id: &uuid::Uuid) -> Option<String> {
    let note = tokio::fs::read_to_string(folder.join(".git").join(MADE)).await;
    let note = note.ok()?;
    let (by, parts) = note.trim_end().split_once('\n')?;
    (by == id.to_string()).then(|| parts.to_owned())
}

/// Whether the Move `id` made the repository at `folder`.
pub(crate) async fn made(folder: &Path, id: &uuid::Uuid) -> bool {
    made_as(folder, id).await.is_some()
}

/// The Move committed: the repository is the user's like any other.
async fn forget_made(folder: &Path) {
    let _ = tokio::fs::remove_file(folder.join(".git").join(MADE)).await;
}

/// Takes back what [`receive`] did: the incoming ref, and the repository if
/// this Move created it and nobody worked in it since.
pub(crate) async fn drop_received(folder: &Path, id: &uuid::Uuid) {
    if take_back(folder, id).await {
        return;
    }
    let mut command = git(folder);
    command.args(["update-ref", "-d", &incoming_ref(id)]);
    let _ = ok(command).await;
}

/// A path as git prints it with `-z`.
fn path_of(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
    }
    #[cfg(not(unix))]
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

/// Removes a repository that a Move created: what git wrote, never a file
/// somebody else put there. Returns `false`, with everything left as it is,
/// if somebody changed files or made commits, or when that can't be told.
async fn take_back(folder: &Path, id: &uuid::Uuid) -> bool {
    // Where the repository goes first, so half of one never stays: from a
    // time before that was cut short, too.
    let aside = folder.with_file_name(format!(".aitvaras-download-{id}"));
    let _ = tokio::fs::remove_dir_all(&aside).await;
    let Folder::Repo { .. } = inspect(folder).await else {
        return false;
    };
    let Some(made_as) = made_as(folder, id).await else {
        return false;
    };
    if own_parts(folder).await != Some(made_as) {
        return false;
    }
    let ask = |args: &'static [&'static str]| {
        let mut command = git(folder);
        command.args(args);
        async move { answer(command).await }
    };
    // Work that git keeps there and none of the commands below shows: in
    // submodules and in other worktrees.
    let has = |name: &str| {
        std::fs::read_dir(folder.join(".git").join(name))
            .is_ok_and(|mut entries| entries.next().is_some())
    };
    if has("modules") || has("worktrees") {
        return false;
    }
    // Everything ever checked out or committed here that no remote has.
    let own = ask(&[
        "rev-list",
        "-n1",
        "--branches",
        "--reflog",
        "--not",
        "--remotes",
    ]);
    let changes = ask(&[
        "status",
        "--porcelain",
        "-z",
        "--ignored",
        "--untracked-files=all",
        "--ignore-submodules=none",
    ]);
    let (Some(own), Some(changes), Some(tracked)) = (
        own.await,
        changes.await,
        ask(&["ls-files", "-v", "-z"]).await,
    ) else {
        return false;
    };
    // Each path after a letter: another one than `H` hides changes to it.
    let tracked: Vec<_> = tracked.split(|byte| *byte == 0).collect();
    let tracked: Vec<_> = tracked.into_iter().filter(|p| !p.is_empty()).collect();
    if tracked.iter().any(|path| !path.starts_with(b"H ")) {
        return false;
    }
    let tracked: Vec<PathBuf> = tracked.iter().map(|path| path_of(&path[2..])).collect();
    // Finder's own file isn't anybody's work, and a file that is gone was
    // perhaps removed here, before the app ended.
    let changed = changes.split(|byte| *byte == 0).any(|entry| {
        !entry.is_empty() && !entry.ends_with(b".DS_Store") && !entry.starts_with(b" D ")
    });
    if !own.is_empty() || (changed && !tracked.is_empty()) {
        return false;
    }
    let folder = folder.to_owned();
    let removed = tokio::task::spawn_blocking(move || {
        let mut parents = BTreeSet::new();
        for path in tracked {
            // A submodule is an empty folder.
            let at = folder.join(&path);
            if std::fs::remove_file(&at).is_err() {
                let _ = std::fs::remove_dir(&at);
            }
            let above = path.ancestors().skip(1);
            parents.extend(above.filter(|p| *p != Path::new("")).map(Path::to_path_buf));
        }
        // The deepest first; one with something else in it stays.
        for parent in parents.iter().rev() {
            let _ = std::fs::remove_file(folder.join(parent).join(".DS_Store"));
            let _ = std::fs::remove_dir(folder.join(parent));
        }
        let repository = folder.join(".git");
        // Another disk than the folder around it can't take it.
        match std::fs::rename(&repository, &aside) {
            Ok(()) => {
                let _ = std::fs::remove_dir_all(&aside);
                true
            }
            Err(_) => std::fs::remove_dir_all(&repository).is_ok(),
        }
    });
    removed.await.unwrap_or(false)
}

/// After the Move committed: checks the branch out and uncommits the WIP
/// commit. A branch of the same name that isn't part of the incoming one
/// is never overwritten; the chat's branch gets a new name instead.
/// Returns the branch it checked out.
pub(crate) async fn apply(
    folder: &Path,
    id: &uuid::Uuid,
    branch: &str,
    wip: bool,
) -> Result<String, GitError> {
    apply_as(folder, id, branch, wip, true).await
}

/// The same; without `worktree` the branch becomes the current one and its
/// files are in the index only, so nothing of the repository (a filter such
/// as LFS, a link) touches the folder.
pub(crate) async fn apply_as(
    folder: &Path,
    id: &uuid::Uuid,
    branch: &str,
    wip: bool,
    worktree: bool,
) -> Result<String, GitError> {
    if inspect(folder).await != (Folder::Repo { clean: true }) {
        return Err(GitError::Refused(
            "The project's folder here changed during the Move.".into(),
        ));
    }
    let incoming = incoming_ref(id);
    let mut name = if valid_branch(folder, branch).await {
        branch.to_owned()
    } else {
        format!("aitvaras/moved-{}", &id.simple().to_string()[..8])
    };
    for n in 2..100 {
        let mut command = git(folder);
        command.args(["rev-parse", "--verify", "-q", &format!("refs/heads/{name}")]);
        if !ok(command).await {
            break;
        }
        let mut command = git(folder);
        command.args([
            "merge-base",
            "--is-ancestor",
            &format!("refs/heads/{name}"),
            &incoming,
        ]);
        if ok(command).await {
            break;
        }
        name = format!("{branch}-moved-{n}");
    }
    if worktree {
        let mut command = git(folder);
        command.args(["checkout", "-q", "-B", &name, &incoming, "--"]);
        run(command, "checkout").await?;
    } else {
        let head = format!("refs/heads/{name}");
        let mut command = git(folder);
        command.args(["update-ref", &head, &incoming]);
        run(command, "update-ref").await?;
        let mut command = git(folder);
        command.args(["symbolic-ref", "HEAD", &head]);
        run(command, "symbolic-ref").await?;
        let mut command = git(folder);
        command.args(["read-tree", "HEAD"]);
        run(command, "read-tree").await?;
    }
    if wip {
        let mut command = git(folder);
        command.args(["reset", "-q", "--mixed", "HEAD~1", "--"]);
        run(command, "reset").await?;
    }
    let mut command = git(folder);
    command.args(["update-ref", "-d", &incoming]);
    let _ = ok(command).await;
    forget_made(folder).await;
    Ok(name)
}

/// After the Move committed, into a checkout another chat works in: the
/// incoming branch becomes a branch of its own for the chat's worktree,
/// under a name no branch has yet (never moving an existing one, which
/// may be checked out). Returns the name.
pub(crate) async fn incoming_branch(
    folder: &Path,
    id: &uuid::Uuid,
    branch: &str,
) -> Result<String, GitError> {
    let incoming = incoming_ref(id);
    let mut command = git(folder);
    command.args([
        "rev-parse",
        "--verify",
        "-q",
        &format!("{incoming}^{{commit}}"),
    ]);
    let tip = run(command, "rev-parse")
        .await
        .map_err(|_| GitError::Refused("The branch that arrived isn't there.".into()))?;
    let first = if valid_branch(folder, branch).await {
        branch.to_owned()
    } else {
        format!("aitvaras/moved-{}", &id.simple().to_string()[..8])
    };
    let mut name = first.clone();
    for n in 2..100 {
        let mut command = git(folder);
        command.args(["rev-parse", "--verify", "-q", &format!("refs/heads/{name}")]);
        if !ok(command).await {
            break;
        }
        name = format!("{first}-moved-{n}");
    }
    // An empty old value: only if no such branch exists.
    let mut command = git(folder);
    command.args(["update-ref", &format!("refs/heads/{name}"), &tip, ""]);
    run(command, "update-ref").await?;
    let mut command = git(folder);
    command.args(["update-ref", "-d", &incoming]);
    let _ = ok(command).await;
    forget_made(folder).await;
    Ok(name)
}

async fn valid_branch(folder: &Path, branch: &str) -> bool {
    if branch.starts_with('-') || branch.len() > 200 {
        return false;
    }
    let mut command = git(folder);
    command.args(["check-ref-format", "--branch", branch]);
    ok(command).await
}

/// The branch the clone at `folder` has checked out.
pub(crate) async fn current_branch(folder: &Path) -> Option<String> {
    let mut command = git(folder);
    command.args(["symbolic-ref", "--short", "-q", "HEAD"]);
    run(command, "symbolic-ref")
        .await
        .ok()
        .filter(|b| !b.is_empty())
}

/// Where a continued chat's branch starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StartPoint {
    /// The newest copy of the original chat's branch here (a ref name such
    /// as `fix-login` or `origin/fix-login`).
    Original(String),
    /// The default branch (such as `origin/main`), because no copy of the
    /// original branch is here.
    Default(String),
}

/// The newest copy of `branch` in the clone at `folder` (its own branch,
/// one a Move left as `<branch>-moved-<n>`, or a remote-tracking one), or
/// the default branch without one.
pub(crate) async fn start_point(
    folder: &Path,
    branch: Option<&str>,
) -> Result<StartPoint, GitError> {
    if let Some(branch) = branch
        && valid_branch(folder, branch).await
    {
        let mut command = git(folder);
        command.args([
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:short)",
            &format!("refs/heads/{branch}"),
            &format!("refs/heads/{branch}-moved-*"),
            &format!("refs/remotes/*/{branch}"),
        ]);
        let refs = run(command, "for-each-ref").await?;
        if let Some(newest) = refs.lines().map(str::trim).find(|r| !r.is_empty()) {
            return Ok(StartPoint::Original(newest.to_owned()));
        }
    }
    let mut command = git(folder);
    command.args(["symbolic-ref", "-q", "--short", "refs/remotes/origin/HEAD"]);
    if let Ok(default) = run(command, "symbolic-ref").await
        && !default.is_empty()
    {
        return Ok(StartPoint::Default(default));
    }
    for name in ["main", "master"] {
        let mut command = git(folder);
        command.args(["rev-parse", "--verify", "-q", &format!("refs/heads/{name}")]);
        if ok(command).await {
            return Ok(StartPoint::Default(name.to_owned()));
        }
    }
    match current_branch(folder).await {
        Some(branch) => Ok(StartPoint::Default(branch)),
        None => Err(GitError::Refused(
            "The project's clone here has no branch to start from.".into(),
        )),
    }
}

/// Creates `name` at `start` in the clean clone at `folder` and checks it
/// out. Hooks don't run.
pub(crate) async fn branch_off(folder: &Path, name: &str, start: &str) -> Result<(), GitError> {
    if inspect(folder).await != (Folder::Repo { clean: true }) {
        return Err(GitError::Refused(
            "The project's folder here has uncommitted changes. Commit or stash them first, so \
             nothing of yours gets mixed in."
                .into(),
        ));
    }
    let mut command = git(folder);
    command.args(["checkout", "-q", "-b", name, start, "--"]);
    run(command, "checkout").await?;
    Ok(())
}

/// Undoes [`branch_off`] when the continued chat couldn't be created: back
/// on the branch the clone had, and the new branch, still without commits
/// of its own, deleted.
pub(crate) async fn undo_branch_off(folder: &Path, name: &str, previous: Option<&str>) {
    let Some(previous) = previous else {
        return;
    };
    let mut command = git(folder);
    command.args(["checkout", "-q", previous, "--"]);
    if !ok(command).await {
        return;
    }
    let mut command = git(folder);
    command.args(["branch", "-q", "-D", "--", name]);
    let _ = ok(command).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
    }

    /// Attack: what a repository's settings name acts as Aitvaras.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_moves_git_has_none_of_aitvarass_grants() {
        use aitvaras_sandbox::spawn::{WAITING_SCRIPT, waiting_shares_our_grants};
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().canonicalize().unwrap().join("repo");
        let filter = dir.path().join("filter");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(&filter, format!("#!/bin/sh\n{WAITING_SCRIPT}/bin/cat\n")).unwrap();
        std::fs::set_permissions(&filter, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        std::fs::write(repo.join(".gitattributes"), "*.txt filter=own\n").unwrap();
        sh(&repo, &["init", "-q", "-b", "main"]);
        sh(&repo, &["add", "-A"]);
        sh(&repo, &["commit", "-q", "-m", "first"]);
        let clean = filter.display().to_string();
        sh(&repo, &["config", "filter.own.clean", &clean]);
        // As long as before, so that git has to compare what is in it.
        std::fs::write(repo.join("a.txt"), "b").unwrap();
        let look = std::thread::spawn(move || waiting_shares_our_grants(&filter));
        assert_eq!(inspect(&repo).await, Folder::Repo { clean: false });
        assert!(!look.join().unwrap());
    }

    /// Linux has names that aren't text; the Mac refuses them.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_failed_move_removes_a_file_whose_name_is_no_text() {
        use std::os::unix::ffi::OsStrExt as _;
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from");
        std::fs::create_dir(&from).unwrap();
        std::fs::write(from.join(std::ffi::OsStr::from_bytes(b"caf\xe9.txt")), "a").unwrap();
        sh(&from, &["init", "-q", "-b", "main"]);
        sh(&from, &["add", "-A"]);
        sh(&from, &["commit", "-q", "-m", "first"]);
        sh(dir.path(), &["clone", "-q", "from", "at"]);
        let at = dir.path().join("at");
        let id = uuid::Uuid::from_u128(7);
        mark_made(&at, &id).await.unwrap();
        drop_received(&at, &id).await;
        assert_eq!(std::fs::read_dir(&at).unwrap().count(), 0);
    }

    /// A Move that fails takes back only what it wrote: not a file that
    /// somebody put there meanwhile, a change, or a commit.
    #[tokio::test]
    async fn a_failed_move_removes_only_what_it_wrote() {
        type Work = fn(&Path);
        let nothing: Work = |_| {};
        let file: Work = |at| std::fs::write(at.join("mine.txt"), "mine").unwrap();
        let ignored: Work = |at| std::fs::write(at.join("sub/.env"), "mine").unwrap();
        let change: Work = |at| std::fs::write(at.join("a.txt"), "mine").unwrap();
        let commit: Work = |at| sh(at, &["commit", "-q", "--allow-empty", "-m", "mine"]);
        let stashed: Work = |at| {
            std::fs::write(at.join("a.txt"), "mine").unwrap();
            sh(at, &["stash", "-q"]);
        };
        let hidden: Work = |at| {
            sh(at, &["update-index", "--skip-worktree", "a.txt"]);
            std::fs::write(at.join("a.txt"), "mine").unwrap();
        };
        let worktree: Work = |at| sh(at, &["worktree", "add", "-q", "--detach", "../wt"]);
        let module: Work = |at| std::fs::create_dir_all(at.join(".git/modules/mine")).unwrap();
        // As if the app had ended while it took the files away.
        let halfway: Work = |at| std::fs::remove_file(at.join("a.txt")).unwrap();
        let no_repository: Work = |at| std::fs::remove_dir_all(at.join(".git")).unwrap();
        let finder: Work = |at| std::fs::write(at.join(".DS_Store"), "").unwrap();
        let folder: Work = |at| std::fs::create_dir(at.join("sub/mine")).unwrap();
        // Work that is only in the repository.
        let tag: Work = |at| sh(at, &["tag", "mine", "FETCH_HEAD"]);
        let branch: Work = |at| sh(at, &["branch", "mine"]);
        let setting: Work = |at| sh(at, &["config", "user.name", "Mine"]);
        let hook: Work = |at| {
            std::fs::create_dir_all(at.join(".git/hooks")).unwrap();
            std::fs::write(at.join(".git/hooks/pre-commit"), "exit 0").unwrap();
        };
        let exclude: Work = |at| {
            std::fs::create_dir_all(at.join(".git/info")).unwrap();
            std::fs::write(at.join(".git/info/exclude"), "mine").unwrap();
        };
        // No work: it looked for news.
        let fetched: Work = |at| sh(at, &["fetch", "-q"]);
        // The user's own clone in the place of the Move's.
        let replaced: Work = |at| {
            std::fs::remove_dir_all(at).unwrap();
            sh(at.parent().unwrap(), &["clone", "-q", "from", "at"]);
        };
        // With the branch from a remote or alone, what is left at the end.
        let all = [".git", ".gitignore", "a.txt", "sub"].as_slice();
        let cases: [(Work, bool, &[&str]); 24] = [
            (nothing, true, &[]),
            (finder, true, &[".DS_Store"]),
            (folder, true, &["sub"]),
            (
                file,
                true,
                &[".git", ".gitignore", "a.txt", "mine.txt", "sub"],
            ),
            (ignored, true, all),
            (change, true, all),
            (commit, true, all),
            (stashed, true, all),
            (hidden, true, all),
            (worktree, true, all),
            (module, true, all),
            (tag, true, all),
            (branch, true, all),
            (setting, true, all),
            (hook, true, all),
            (exclude, true, all),
            (fetched, true, &[]),
            (replaced, true, all),
            (tag, false, &[".git"]),
            (halfway, true, &[]),
            (no_repository, true, &[".gitignore", "a.txt", "sub"]),
            (nothing, false, &[]),
            (file, false, &["mine.txt"]),
            (commit, false, &[".git"]),
        ];
        for (n, (work, cloned, left)) in cases.into_iter().enumerate() {
            let dir = tempfile::tempdir().unwrap();
            // Around it all, a repository that is none of the Move's.
            sh(dir.path(), &["init", "-q"]);
            let from = dir.path().join("from");
            std::fs::create_dir_all(from.join("sub")).unwrap();
            for (name, text) in [("a.txt", "a"), ("sub/b.txt", "b"), (".gitignore", ".env")] {
                std::fs::write(from.join(name), text).unwrap();
            }
            sh(&from, &["init", "-q", "-b", "main"]);
            sh(&from, &["add", "-A"]);
            sh(&from, &["commit", "-q", "-m", "first"]);
            let at = dir.path().join("at");
            if cloned {
                sh(dir.path(), &["clone", "-q", "from", "at"]);
            } else {
                sh(dir.path(), &["init", "-q", "at"]);
            }
            let id = uuid::Uuid::from_u128(7);
            let main = format!("main:{}", incoming_ref(&id));
            mark_made(&at, &id).await.unwrap();
            sh(&at, &["fetch", "-q", "../from", &main]);
            work(&at);
            // As if the app had ended while it deleted the repository.
            let aside = dir.path().join(format!(".aitvaras-download-{id}"));
            std::fs::create_dir_all(aside.join("objects")).unwrap();
            drop_received(&at, &id).await;
            assert!(!aside.exists(), "case {n}");
            let mut found: Vec<_> = std::fs::read_dir(&at)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            found.sort();
            assert_eq!(found, left, "case {n}");
            if at.join(".git").exists() {
                let mut command = git(&at);
                command.args(["rev-parse", "-q", "--verify", &incoming_ref(&id)]);
                assert!(!ok(command).await, "case {n}");
            }
        }
    }

    /// A Move into a repository that an earlier Move made takes back only
    /// its own ref when it fails.
    #[tokio::test]
    async fn a_failed_move_leaves_what_another_move_made() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("at");
        sh(dir.path(), &["init", "-q", "at"]);
        let [earlier, failed] = [7, 8].map(uuid::Uuid::from_u128);
        mark_made(&at, &earlier).await.unwrap();
        assert!(made(&at, &earlier).await && !made(&at, &failed).await);
        drop_received(&at, &failed).await;
        assert!(at.join(".git").exists());
        drop_received(&at, &earlier).await;
        assert!(!at.join(".git").exists());
    }

    /// A branch name comes from another device's mirror head: nothing in
    /// it may act as an option, a revision expression or a pattern.
    #[tokio::test]
    async fn a_hostile_branch_name_from_a_mirror_starts_from_the_default_branch() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        sh(repo, &["init", "-q", "-b", "main"]);
        sh(repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
        sh(repo, &["branch", "-q", "other"]);
        for hostile in [
            "-x",
            "--upload-pack=touch pwned",
            "@{-1}",
            "*",
            "o*",
            "main..other",
            "../other",
            "refs/heads/other",
            "",
        ] {
            assert_eq!(
                start_point(repo, Some(hostile)).await.unwrap(),
                StartPoint::Default("main".into()),
                "{hostile:?}"
            );
        }
        assert!(!repo.join("pwned").exists());
        assert_eq!(
            start_point(repo, Some("other")).await.unwrap(),
            StartPoint::Original("other".into())
        );
    }

    const RECEIVE_IN: &str = "AITVARAS_TEST_RECEIVE_IN";
    const RECEIVE_TIP: &str = "AITVARAS_TEST_RECEIVE_TIP";

    /// The child process of the test below; does nothing on its own.
    #[tokio::test]
    async fn receives_for_the_test_that_started_it() {
        let Some(dir) = std::env::var_os(RECEIVE_IN).map(PathBuf::from) else {
            return;
        };
        let tip = std::env::var(RECEIVE_TIP).unwrap();
        let id = uuid::Uuid::nil();
        receive(
            &dir.join("target"),
            &id,
            &dir.join("bundle"),
            &tip,
            None,
            false,
            std::future::ready(false),
        )
        .await
        .unwrap();
    }

    /// The device that receives a branch keeps it to itself, whatever its
    /// environment points git at (#228).
    #[tokio::test]
    async fn a_received_branch_never_lands_in_another_repository() {
        let dir = tempfile::tempdir().unwrap();
        let [source, other] = ["source", "other"].map(|name| dir.path().join(name));
        for repo in [&source, &other] {
            std::fs::create_dir(repo).unwrap();
            sh(repo, &["init", "-q", "-b", "main"]);
        }
        std::fs::write(source.join("a.txt"), "moved\n").unwrap();
        sh(&source, &["add", "-A"]);
        sh(&source, &["commit", "-q", "-m", "first"]);
        let bundle = dir.path().join("bundle");
        let id = uuid::Uuid::nil();
        let packed = pack(&source, &id, &bundle, &dir.path().join("scratch"), &[])
            .await
            .unwrap();
        let common = other.join(".git");
        let objects = common.join("objects");
        // A clone that already holds the commit: git would leave it out.
        let alternate = source.join(".git/objects");
        for (variable, value) in [
            ("GIT_COMMON_DIR", &common),
            ("GIT_OBJECT_DIRECTORY", &objects),
            ("GIT_ALTERNATE_OBJECT_DIRECTORIES", &alternate),
        ] {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "moves::git::tests::receives_for_the_test_that_started_it",
                    "--exact",
                ])
                .env(RECEIVE_IN, dir.path())
                .env(RECEIVE_TIP, &packed.tip)
                .env(variable, value)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success() && text.contains("1 passed"),
                "{variable}: {text}"
            );
            // The branch is in the target, whole, and nowhere else.
            let target = dir.path().join("target");
            sh(&target, &["fsck", "--full", &packed.tip]);
            let mut command = git(&other);
            command.args(["cat-file", "-e", &packed.tip]);
            assert!(!ok(command).await, "{variable}: written elsewhere");
            std::fs::remove_dir_all(&target).unwrap();
        }
    }

    #[tokio::test]
    async fn an_undone_branch_off_leaves_the_clone_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        sh(repo, &["init", "-q", "-b", "main"]);
        sh(repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
        branch_off(repo, "aitvaras/chat-1234abcd", "main")
            .await
            .unwrap();
        assert_eq!(
            current_branch(repo).await.as_deref(),
            Some("aitvaras/chat-1234abcd")
        );
        undo_branch_off(repo, "aitvaras/chat-1234abcd", Some("main")).await;
        assert_eq!(current_branch(repo).await.as_deref(), Some("main"));
        let mut command = git(repo);
        command.args(["branch", "--list", "aitvaras/*"]);
        assert_eq!(run(command, "branch").await.unwrap(), "");
    }
}

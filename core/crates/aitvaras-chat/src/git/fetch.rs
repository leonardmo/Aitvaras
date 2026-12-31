//! Fetching a repository's remote for an agent (#686).
//!
//! The fetch runs with the user's own login, outside the sandbox, on a
//! repository an agent may have prepared: its settings can name programs
//! (`remote.origin.uploadpack`, `core.sshCommand`, `credential.helper`) and
//! its folders can be links. So git never fetches in it:
//!
//! 1. A repository of Aitvaras's own, in a folder no agent writes, fetches
//!    from the address Aitvaras knows. It only borrows the other's objects.
//! 2. What arrived is put into the repository by git commands that run in the
//!    sandbox, without network, where neither a setting nor a link gets out.
//!
//! Only the remote's branches move (`refs/remotes/origin/…`), never a branch
//! of the user's, a tag, or the checkout.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use aitvaras_agents::sandbox::{SandboxSpec, git_protected};
use aitvaras_agents::{Prepared, ProcessSpec};
use aitvaras_sandbox::spawn;

use super::clone::{run_whole, towards};
use super::{CloneError, Git, GitError, RepoAddress, canonical, command, object_id, run};

const TIMEOUT: Duration = Duration::from_secs(600);
const IMPORT: Duration = Duration::from_secs(300);
const REMOTE: &str = "refs/remotes/origin/";

/// Puts the packs in `$1` and the ref changes in `$2` into the repository
/// `$3`, after removing the refs in `$4`: git can't remove `topic` and add
/// `topic/x` in one go. The hooks stay off, and nothing is fetched on the way.
const PUT: &str = r#"set -e
g() { git -c core.hooksPath=/dev/null -c core.fsmonitor=false --git-dir="$repo" "$@"; }
packs=$1 refs=$2 repo=$3 gone=$4
for pack in "$packs"/*.pack; do
  [ -f "$pack" ] || continue
  g index-pack --stdin < "$pack" > /dev/null
done
g update-ref --no-deref --stdin < "$gone"
g update-ref --no-deref --stdin < "$refs"
"#;

/// A branch of the remote that moved: its name, where it was and where it is.
/// `None` for one that was new, and for one that had to go because a new one
/// takes its name as a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    pub branch: String,
    pub from: Option<String>,
    pub to: Option<String>,
}

/// How the commands that write into the repository run.
#[derive(Clone, Debug)]
pub struct Import {
    pub sandbox: SandboxSpec,
    pub env: Vec<(String, String)>,
}

fn other(message: &str) -> CloneError {
    CloneError::Other(message.into())
}

/// Git's own words stay out: it quotes lines of files it can't read, and an
/// agent can put a link to any file of the user's in the repository's place
/// for them (`shallow`, `packed-refs`, `objects/info/alternates`).
pub(super) fn unquoted(error: GitError) -> CloneError {
    match CloneError::from(error) {
        CloneError::Other(_) => other("git can't work with the repository as it is"),
        known => known,
    }
}

/// What a fetch did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fetched {
    pub moved: Vec<Moved>,
    /// Branches whose name isn't text, which git can fetch and Aitvaras can't
    /// name.
    pub left_out: usize,
}

/// What the remote says it has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Heads {
    /// The commit of each branch, under the names they get here.
    pub branches: BTreeMap<String, String>,
    pub default: Option<String>,
    left_out: usize,
}

impl Heads {
    pub fn of(&self, branch: &str) -> Option<&String> {
        self.branches.get(&format!("{REMOTE}{branch}"))
    }
}

/// A repository of Aitvaras's own, in a folder no agent writes, that borrows
/// the objects of the project's. Everything that needs the user's login runs
/// in it.
#[derive(Debug)]
pub(super) struct Staging {
    dir: tempfile::TempDir,
    own: PathBuf,
    pub common: PathBuf,
    /// The remote's branches as the project's repository lists them.
    listed: BTreeMap<String, String>,
    /// Names of remote branches that are links to another ref.
    links: BTreeSet<String>,
}

impl Staging {
    pub async fn open(git: &Git, folder: &Path) -> Result<Self, CloneError> {
        let dir = tempfile::Builder::new()
            .prefix("aitvaras-fetch-")
            .tempdir()
            .map_err(|error| no_room(&error))?;
        let own = canonical(dir.path()).join("own.git");
        // Not held while the network is slow: the user may commit meanwhile.
        let repo = git.open(folder).await?;
        let common = repo.common().to_path_buf();
        prepare(&common, &own).await?;
        let refs = repo.read(
            folder,
            &[
                "for-each-ref",
                "--format=%(objectname) %(symref) %(refname)",
                REMOTE,
            ],
            "for-each-ref",
        );
        let (listed, links) = parse_refs(&refs.await.map_err(unquoted)?);
        Ok(Staging {
            dir,
            own,
            common,
            listed,
            links,
        })
    }

    /// Names come from what the remote says and go through no file here: a
    /// disk that ignores case, as most Macs have, would mix up `Feature/a`
    /// and `feature/b`. So the own repository only has numbers.
    pub async fn ask(&self, address: &RepoAddress) -> Result<Heads, CloneError> {
        let mut ask = towards(address).await;
        ask.arg(format!("--git-dir={}", self.own.display()))
            .args(["ls-remote", "-q", "--symref", "--"])
            .args([address.as_str(), "HEAD", "refs/heads/*"]);
        Ok(parse_heads(&in_time(ask, "ls-remote").await?))
    }

    /// What the names lead to in the project's repository. Not what it lists:
    /// on a disk that ignores case, `Feature/b` can hide an older `feature/b`.
    async fn resolved(
        &self,
        git: &Git,
        folder: &Path,
        heads: &Heads,
    ) -> Result<BTreeMap<String, String>, CloneError> {
        let names: Vec<&String> = (heads.branches.keys())
            .chain(self.listed.keys())
            .filter(|name| !self.links.contains(*name))
            .collect();
        let asked: String = names.iter().map(|name| format!("{name}\n")).collect();
        let repo = git.open(folder).await?;
        let mut command = repo.command(folder);
        command
            .env("GIT_NO_LAZY_FETCH", "1")
            .stdin(self.input("names", &asked)?)
            .args(["cat-file", "--batch-check=%(objectname)"]);
        let said = run(command, "cat-file").await.map_err(unquoted)?;
        if said.lines().count() != names.len() {
            return Err(other("git can't work with the repository as it is"));
        }
        Ok(names
            .into_iter()
            .zip(said.lines())
            // `<name> missing` for one that isn't there.
            .filter(|(_, id)| object_id(id))
            .map(|(name, id)| (name.clone(), id.to_owned()))
            .collect())
    }

    /// A file beside the own repository.
    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub fn input(&self, name: &str, text: &str) -> Result<std::fs::File, CloneError> {
        let path = self.path(name);
        std::fs::write(&path, text)
            .and_then(|()| std::fs::File::open(&path))
            .map_err(|error| no_room(&error))
    }

    /// Brings the branches `names` over and puts the commits they were at then
    /// into `heads`: they may have moved since the remote was asked.
    pub async fn receive(
        &self,
        address: &RepoAddress,
        names: &[String],
        heads: &mut Heads,
    ) -> Result<(), CloneError> {
        if names.is_empty() {
            return Ok(());
        }
        // What is there already, so only the rest is sent.
        let known: BTreeSet<&String> = self.listed.values().collect();
        let known: String = (known.iter().enumerate())
            .map(|(n, id)| format!("update refs/known/{n} {id}\n"))
            .collect();
        let mut note = self.git();
        note.args(["update-ref", "--stdin"]);
        // One that names no object here only costs a longer download.
        let _ = with_input(note, known).await;

        let specs: String = (names.iter().enumerate())
            .map(|(n, name)| {
                let branch = name.strip_prefix(REMOTE).unwrap_or(name);
                format!("+refs/heads/{branch}:refs/new/{n}\n")
            })
            .collect();
        let mut fetch = towards(address).await;
        fetch
            .stdin(self.input("wanted", &specs)?)
            .arg(format!("--git-dir={}", self.own.display()))
            .args(["-c", "fetch.unpackLimit=1", "-c", "transfer.unpackLimit=1"])
            .args([
                "-c",
                "transfer.bundleURI=false",
                "-c",
                "core.alternateRefsCommand=true",
            ])
            .args(["-c", "fetch.writeCommitGraph=false", "-c", "gc.auto=0"])
            .args(["fetch", "-q", "--no-tags", "--no-recurse-submodules"])
            .args(["--no-write-fetch-head", "--stdin", "--"])
            .arg(address.as_str());
        in_time(fetch, "fetch").await?;
        for (n, name) in names.iter().enumerate() {
            let mut read = self.git();
            read.args(["rev-parse", "--verify", "-q", &format!("refs/new/{n}")]);
            let id = run(read, "rev-parse").await.map_err(unquoted)?;
            heads.branches.insert(name.clone(), id.trim().to_owned());
        }
        Ok(())
    }

    /// Brings `branches` over where the project's repository doesn't have
    /// them as they are now.
    pub async fn receive_new(
        &self,
        address: &RepoAddress,
        branches: &[&str],
        heads: &mut Heads,
    ) -> Result<(), CloneError> {
        let names: Vec<String> = branches
            .iter()
            .map(|branch| format!("{REMOTE}{branch}"))
            .filter(|name| {
                let now = heads.branches.get(name);
                now.is_some() && now != self.listed.get(name)
            })
            .collect();
        self.receive(address, &names, heads).await
    }

    pub fn git_dir(&self) -> &Path {
        &self.own
    }

    /// git in the own repository.
    pub fn git(&self) -> tokio::process::Command {
        in_own(&self.own)
    }

    /// Writes what came over and the changed refs into the project's
    /// repository, inside the sandbox.
    async fn put_back(
        &self,
        git: &Git,
        folder: &Path,
        updates: &str,
        deletes: &str,
        import: Import,
    ) -> Result<(), CloneError> {
        let (changes, removed) = (self.path("refs"), self.path("gone"));
        std::fs::write(&changes, updates)
            .and_then(|()| std::fs::write(&removed, deletes))
            .map_err(|error| no_room(&error))?;
        let _repo = git.open(folder).await?;
        let packs = self.own.join("objects/pack");
        put([&packs, &changes, &self.common, &removed], import).await
    }

    /// Notes in the project's repository that `branch` is at `commit` on the
    /// remote, as git does after a push.
    pub async fn note_pushed(
        &self,
        git: &Git,
        folder: &Path,
        branch: &str,
        commit: &str,
        import: Import,
    ) -> Result<(), CloneError> {
        let update = format!("update {REMOTE}{branch} {commit}\n");
        self.put_back(git, folder, &update, "", import).await
    }
}

fn no_room(error: &std::io::Error) -> CloneError {
    other(&format!("There is no room to fetch: {error}"))
}

/// Fetches the branches at `address` into the repository of `folder`.
pub async fn fetch(
    git: &Git,
    folder: &Path,
    address: &RepoAddress,
    import: Import,
) -> Result<Fetched, CloneError> {
    let staging = Staging::open(git, folder).await?;
    let mut heads = staging.ask(address).await?;
    let left_out = heads.left_out;
    let before = staging.resolved(git, folder, &heads).await?;
    let new: Vec<String> = heads
        .branches
        .iter()
        .filter(|(name, id)| before.get(*name) != Some(*id))
        .map(|(name, _)| name.clone())
        .collect();
    if new.is_empty() {
        return Ok(Fetched {
            left_out,
            ..Default::default()
        });
    }
    staging.receive(address, &new, &mut heads).await?;
    let after = heads.branches;
    // Deleted ones stay, as in `git fetch`, unless a new one needs the name.
    // The case doesn't tell two folders apart on a Mac's disk.
    let in_the_way = |old: &str, new: &str| {
        let (old, new) = (old.to_lowercase(), new.to_lowercase());
        let below = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|rest| rest.starts_with('/'));
        below(&old, &new) || below(&new, &old)
    };
    let added: Vec<&String> = (after.keys())
        .filter(|name| !before.contains_key(*name))
        .collect();
    let gone: BTreeMap<_, _> = before
        .iter()
        .filter(|(old, _)| !after.contains_key(*old))
        .filter(|(old, _)| added.iter().any(|new| in_the_way(old, new)))
        .collect();
    let change = |name: &String, to: Option<&String>| Moved {
        branch: name.strip_prefix(REMOTE).unwrap_or(name).to_owned(),
        from: before.get(name).cloned(),
        to: to.cloned(),
    };
    let moved: Vec<Moved> = gone
        .keys()
        .map(|name| change(name, None))
        .chain(
            after
                .iter()
                .filter(|(name, id)| before.get(*name) != Some(*id))
                .map(|(name, id)| change(name, Some(id))),
        )
        .collect();
    let deletes: String = gone
        .iter()
        .map(|(name, id)| format!("delete {name} {id}\n"))
        .collect();
    let updates: String = after
        .iter()
        .filter(|(name, id)| before.get(*name) != Some(*id))
        .map(|(name, id)| format!("update {name} {id}\n"))
        .collect();
    if !moved.is_empty() {
        let put = staging.put_back(git, folder, &updates, &deletes, import);
        put.await?;
    }
    Ok(Fetched { moved, left_out })
}

/// The own repository, which reads the other's objects.
async fn prepare(common: &Path, own: &Path) -> Result<(), CloneError> {
    if !common.ends_with(".git") {
        return Err(other(
            "The repository keeps its git folder elsewhere, so Aitvaras can't fetch into it.",
        ));
    }
    let objects = common.join("objects");
    // A link here could lead to another repository's.
    if canonical(&objects) != objects {
        return Err(other(
            "The repository keeps its objects elsewhere, so Aitvaras can't fetch into it.",
        ));
    }
    // Its settings as data, without what they include.
    let config = |key: &'static str| {
        let mut command = command(Path::new("/"));
        command
            .args(["config", "--no-includes", "--file"])
            .arg(common.join("config"))
            .args(["--get-regexp", key]);
        async move { run(command, "config").await.unwrap_or_default() }
    };
    if !config(r"^(extensions\.partialclone|remote\..*\.promisor)$")
        .await
        .is_empty()
    {
        return Err(other(
            "The repository is a partial clone, which Aitvaras can't fetch into.",
        ));
    }
    let format = match config(r"^extensions\.objectformat$")
        .await
        .to_ascii_lowercase()
    {
        text if text.ends_with("sha256") => "sha256",
        _ => "sha1",
    };
    let mut init = command(Path::new("/"));
    init.args(["init", "-q", "--bare", "--template="])
        .arg(format!("--object-format={format}"))
        .arg(own);
    run(init, "init").await.map_err(unquoted)?;
    let write = || {
        std::fs::create_dir_all(own.join("objects/info"))?;
        let mut line = objects.into_os_string();
        line.push("\n");
        std::fs::write(own.join("objects/info/alternates"), line.as_encoded_bytes())?;
        match shallow(&common.join("shallow")) {
            Some(shallow) => std::fs::write(own.join("shallow"), shallow),
            None => Ok(()),
        }
    };
    write().map_err(|error| no_room(&error))
}

/// Where the history of a shallow clone ends. Only a file of object names:
/// behind a link could be any file of the user's, and git quotes what it
/// can't read.
fn shallow(path: &Path) -> Option<String> {
    const MAX: u64 = 4 * 1024 * 1024;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    text.lines().all(object_id).then_some(text)
}

/// Without the shortcuts git keeps beside the objects, which an agent can
/// write: they say what a commit's parents are without looking at it.
pub(super) const PLAIN: [&str; 4] = [
    "-c",
    "core.commitGraph=false",
    "-c",
    "core.multiPackIndex=false",
];

fn in_own(own: &Path) -> tokio::process::Command {
    let mut git = command(Path::new("/"));
    git.arg(format!("--git-dir={}", own.display())).args(PLAIN);
    git
}

pub(super) async fn with_input(
    mut command: tokio::process::Command,
    input: String,
) -> Result<(), GitError> {
    use tokio::io::AsyncWriteExt;
    command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = super::disclaimed(&mut command)
        .and_then(|()| command.spawn())
        .map_err(|error| super::not_started("update-ref", &error))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes()).await;
    }
    let _ = child.wait().await;
    Ok(())
}

/// What stands for bytes that aren't text, in what git printed.
const NOT_TEXT: char = char::REPLACEMENT_CHARACTER;

/// The remote's branches by name, and the links among them (`origin/HEAD`, or
/// one an agent made), which aren't branches.
fn parse_refs(text: &str) -> (BTreeMap<String, String>, BTreeSet<String>) {
    let (mut listed, mut links) = (BTreeMap::new(), BTreeSet::new());
    for line in text.lines() {
        let Some((id, rest)) = line.split_once(' ') else {
            continue;
        };
        let Some((symref, name)) = rest.split_once(' ') else {
            continue;
        };
        let Some(branch) = name.strip_prefix(REMOTE) else {
            continue;
        };
        if !symref.is_empty() {
            links.insert(name.to_owned());
        } else if object_id(id) && branch != "HEAD" && !branch.contains(NOT_TEXT) {
            listed.insert(name.to_owned(), id.to_owned());
        }
    }
    (listed, links)
}

/// What `git ls-remote --symref` prints. A branch whose name git wouldn't
/// allow, or that isn't text, is left out.
fn parse_heads(text: &str) -> Heads {
    let odd = |c: char| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c);
    let mut heads = Heads::default();
    for line in text.lines() {
        let Some((id, name)) = line.split_once('\t') else {
            continue;
        };
        if name == "HEAD" {
            if let Some(branch) = id.strip_prefix("ref: refs/heads/") {
                heads.default = Some(branch.to_owned());
            }
            continue;
        }
        let Some(branch) = name.strip_prefix("refs/heads/") else {
            continue;
        };
        if !object_id(id) || branch == "HEAD" || branch.contains(odd) {
            continue;
        }
        if branch.contains(NOT_TEXT) {
            heads.left_out += 1;
        } else {
            heads
                .branches
                .insert(format!("{REMOTE}{branch}"), id.to_owned());
        }
    }
    heads
}

/// Runs a command that talks to the remote.
async fn in_time(command: tokio::process::Command, what: &str) -> Result<String, CloneError> {
    match tokio::time::timeout(TIMEOUT, run_whole(command, what)).await {
        Ok(done) => done.map_err(unquoted),
        Err(_) => Err(CloneError::Unreachable),
    }
}

async fn put(paths: [&Path; 4], import: Import) -> Result<(), CloneError> {
    let [_, refs, common, _] = paths;
    let Import { mut sandbox, env } = import;
    sandbox.hosts = Default::default();
    sandbox.gateway = None;
    sandbox.policy.write_dir(common);
    // Where the sandbox has a temp folder of its own, this shows ours.
    if let Some(staging) = refs.parent() {
        sandbox.policy.write_dir(staging);
    }
    if let Some(checkout) = common.parent() {
        for (path, missing) in git_protected(checkout) {
            sandbox.policy.protect(&path, missing);
        }
    }
    let mut args: Vec<String> = ["-c", PUT, "sh"].map(str::to_owned).to_vec();
    args.extend(paths.map(|path| path.to_string_lossy().into_owned()));
    let mut env = env;
    env.retain(|(key, _)| !key.starts_with("GIT_"));
    for (key, value) in [
        ("GIT_NO_LAZY_FETCH", "1"),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("LC_ALL", "C"),
    ] {
        env.retain(|(set, _)| set != key);
        env.push((key.into(), value.into()));
    }
    let prepared = Prepared::new(&ProcessSpec {
        program: PathBuf::from("/bin/sh"),
        args,
        cwd: common.to_path_buf(),
        env,
        sandbox: Some(sandbox),
        pi: None,
        model: None,
    })
    .map_err(|error| {
        other(&format!(
            "Aitvaras couldn't write into the repository: {error}"
        ))
    })?;
    let failed = |why: String| {
        other(&format!(
            "Aitvaras couldn't write into the repository: {why}"
        ))
    };
    let mut child = spawn::spawn(&prepared.command).map_err(|error| failed(error.to_string()))?;
    drop(child.stdin.take());
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let work = async {
        tokio::join!(drained(stdout), drained(stderr));
        child.wait().await
    };
    let Ok(status) = tokio::time::timeout(IMPORT, work).await else {
        return Err(failed("it took too long".into()));
    };
    if status.is_ok_and(|status| status.success()) {
        Ok(())
    } else {
        Err(failed("git refused it".into()))
    }
}

/// Reads what a command says, which nobody needs ([`unquoted`]).
async fn drained(stream: Option<spawn::ChildOutput>) {
    if let Some(mut stream) = stream {
        let _ = tokio::io::copy(&mut stream, &mut tokio::io::sink()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_branches_with_a_plain_name_are_fetched() {
        let id = "a".repeat(40);
        let names = [
            "refs/heads/main",
            "refs/heads/it's/\"x\"",
            "refs/heads/HEAD",
            "refs/heads/x:refs/heads/main",
            "refs/heads/*",
            "refs/heads/a b",
            "refs/tags/v1",
            "refs/heads/caf\u{fffd}",
            "--upload-pack=x",
        ];
        let text = names.map(|name| format!("{id}\t{name}\n")).concat();
        let text =
            format!("ref: refs/heads/main\tHEAD\n{id}\tHEAD\n{text}short\trefs/heads/bad\nx\n");
        let heads = parse_heads(&text);
        assert_eq!(heads.default.as_deref(), Some("main"));
        assert_eq!(heads.left_out, 1);
        let kept: Vec<String> = heads.branches.into_keys().collect();
        assert_eq!(
            kept,
            ["it's/\"x\"", "main"].map(|name| format!("{REMOTE}{name}"))
        );
    }
}

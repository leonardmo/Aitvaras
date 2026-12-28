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

use std::collections::BTreeMap;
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
fn unquoted(error: GitError) -> CloneError {
    match CloneError::from(error) {
        CloneError::Other(_) => other("git can't work with the repository as it is"),
        known => known,
    }
}

/// Fetches the branches at `address` into the repository of `folder`.
pub async fn fetch(
    git: &Git,
    folder: &Path,
    address: &RepoAddress,
    import: Import,
) -> Result<Vec<Moved>, CloneError> {
    let staging = tempfile::Builder::new()
        .prefix("aitvaras-fetch-")
        .tempdir()
        .map_err(|error| other(&format!("There is no room to fetch: {error}")))?;
    let own = canonical(staging.path()).join("own.git");
    let (common, before) = {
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
        (common, parse_refs(&refs.await.map_err(unquoted)?))
    };
    // What is there already, so only the rest is sent.
    let list = |refs: &BTreeMap<String, String>| {
        refs.iter()
            .map(|(name, id)| format!("update {name} {id}\n"))
            .collect::<String>()
    };
    let mut known = in_own(&own);
    known.args(["update-ref", "--stdin"]);
    // One that names no object here only costs a longer download.
    let _ = with_input(known, list(&before)).await;

    let mut fetch = towards(address).await;
    fetch
        .arg(format!("--git-dir={}", own.display()))
        .args(["-c", "fetch.unpackLimit=1", "-c", "transfer.unpackLimit=1"])
        .args([
            "-c",
            "transfer.bundleURI=false",
            "-c",
            "core.alternateRefsCommand=true",
        ])
        .args(["-c", "fetch.writeCommitGraph=false", "-c", "gc.auto=0"])
        .args(["fetch", "-q", "--no-tags", "--no-recurse-submodules"])
        // Only here: `topic` may be in the way of a new `topic/x`.
        .args(["--prune", "--no-write-fetch-head", "--"])
        .args([address.as_str(), "+refs/heads/*:refs/remotes/origin/*"]);
    match tokio::time::timeout(TIMEOUT, run_whole(fetch, "fetch")).await {
        Ok(done) => drop(done.map_err(unquoted)?),
        Err(_) => return Err(CloneError::Unreachable),
    }

    let mut refs = in_own(&own);
    refs.args([
        "for-each-ref",
        "--format=%(objectname) %(symref) %(refname)",
        REMOTE,
    ]);
    let after = parse_refs(&run(refs, "for-each-ref").await.map_err(unquoted)?);
    // Deleted ones stay, as in `git fetch`, unless a new one needs the name.
    // The case doesn't tell two names apart on a Mac's disk. A name that only
    // changed its case isn't in the way there, and may be a live branch that
    // the own repository read back under another one's folder.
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
    if moved.is_empty() {
        return Ok(moved);
    }
    let (changes, removed) = (staging.path().join("refs"), staging.path().join("gone"));
    let deletes: String = gone
        .iter()
        .map(|(name, id)| format!("delete {name} {id}\n"))
        .collect();
    let lines = after
        .into_iter()
        .filter(|(name, id)| before.get(name) != Some(id));
    std::fs::write(&changes, list(&lines.collect()))
        .and_then(|()| std::fs::write(&removed, deletes))
        .map_err(|error| other(&format!("There is no room to fetch: {error}")))?;
    let _repo = git.open(folder).await?;
    put(
        [&own.join("objects/pack"), &changes, &common, &removed],
        import,
    )
    .await?;
    Ok(moved)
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
    write().map_err(|error| other(&format!("There is no room to fetch: {error}")))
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

fn in_own(own: &Path) -> tokio::process::Command {
    let mut git = command(Path::new("/"));
    git.arg(format!("--git-dir={}", own.display()));
    git
}

async fn with_input(mut command: tokio::process::Command, input: String) -> Result<(), GitError> {
    use tokio::io::AsyncWriteExt;
    let mut child = command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| super::not_started("update-ref", &error))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes()).await;
    }
    let _ = child.wait().await;
    Ok(())
}

/// The remote's branches by name. A link among them (`origin/HEAD`, or one
/// an agent made) isn't one.
fn parse_refs(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (id, rest) = line.split_once(' ')?;
            let (symref, name) = rest.split_once(' ')?;
            let branch = name.strip_prefix(REMOTE)?;
            (object_id(id) && symref.is_empty() && branch != "HEAD")
                .then(|| (name.to_owned(), id.to_owned()))
        })
        .collect()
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

//! Pushing a chat's branch for an agent (#686).
//!
//! The rules are those of the Changes view's Push ([`Repo::may_push`]). Only
//! the way differs, because nobody may have looked: like a fetch for an agent
//! (see `fetch.rs`), it runs in a repository of Aitvaras's own, so no hook,
//! setting or remote in the project's repository counts.
//!
//! [`Push::look`] finds out what a push would do, for the card and the
//! reviewer. [`Push::send`] does exactly that, or nothing.
//!
//! [`Repo::may_push`]: super::Repo::may_push

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::changes::is_default;
use super::clone::{run_whole, towards};
use super::fetch::{Heads, Staging, unquoted};
use super::{CloneError, Git, GitError, Import, RepoAddress, run};

const TIMEOUT: Duration = Duration::from_secs(600);
/// Commits a card lists at most.
const MAX_COMMITS: usize = 20;
/// Characters of one of them.
const MAX_SUBJECT: usize = 200;
/// Changed folders looked into for YAML files. With more, one counts as
/// changed.
const MAX_FOLDERS: usize = 200;
const GITLAB_CI: &[u8] = b".gitlab-ci.yml";

/// One push, looked at and fixed.
#[derive(Debug)]
pub struct Push {
    staging: Staging,
    folder: PathBuf,
    pub address: RepoAddress,
    pub branch: String,
    /// What the branch is moved to.
    pub commit: String,
    /// Where the remote has it; `None` when it's new there.
    pub from: Option<String>,
    /// The new commits, newest first, as `<short id> <subject>`.
    pub commits: Vec<String>,
    /// How many there are, listed or not.
    pub count: usize,
    /// It changes what runs there after a push.
    pub workflows: bool,
    runs: Runs,
}

/// What the remote runs by itself, and from which files it takes that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Runs {
    GitHub,
    /// `custom`: the other file the project names instead of GitLab's usual
    /// one; empty when nobody could tell.
    GitLab {
        custom: Option<String>,
    },
    /// A server Aitvaras doesn't know: any of them.
    Unknown,
}

/// Why nothing was pushed, for the agent.
pub type Why = String;

fn words(error: CloneError) -> Why {
    format!("Nothing was pushed: {error}.")
}

/// Aitvaras's own refusals as they are, git's words never.
fn why(error: GitError) -> Why {
    match error {
        GitError::Refused(why) => {
            format!("Nothing was pushed: {}.", why.trim_end_matches('.'))
        }
        error => words(unquoted(error)),
    }
}

fn forged() -> Why {
    "Nothing was pushed: the repository's objects aren't what their names say. `git fsck` may \
     tell more."
        .into()
}

async fn read(command: tokio::process::Command) -> Result<String, Why> {
    run(command, "push").await.map_err(why)
}

/// One line of a folder in git.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    mode: Vec<u8>,
    name: Vec<u8>,
    id: String,
}

fn entries(mut tree: &[u8], id_length: usize) -> Option<Vec<Entry>> {
    let mut found = Vec::new();
    while !tree.is_empty() {
        let space = tree.iter().position(|b| *b == b' ')?;
        let end = tree
            .iter()
            .position(|b| *b == 0)
            .filter(|end| *end > space)?;
        let id = tree.get(end + 1..end + 1 + id_length)?;
        found.push(Entry {
            mode: tree[..space].to_vec(),
            name: tree[space + 1..end].to_vec(),
            id: id.iter().map(|b| format!("{b:02x}")).collect(),
        });
        tree = &tree[end + 1 + id_length..];
    }
    Some(found)
}

impl Push {
    /// What pushing `branch`, checked out in `folder`, to `address` would do.
    /// `Ok(None)` when the remote has all of it.
    pub async fn look(
        git: &Git,
        folder: &Path,
        branch: &str,
        address: &RepoAddress,
        runs: Runs,
    ) -> Result<Option<Self>, Why> {
        let commit = tip(git, folder, branch).await.map_err(why)?;
        let staging = Staging::open(git, folder).await.map_err(words)?;
        let mut heads = staging.ask(address).await.map_err(words)?;
        refuse_default(&heads, branch).map_err(why)?;
        let from = heads.of(branch).cloned();
        if from.as_ref() == Some(&commit) {
            return Ok(None);
        }
        let default = heads.default.clone();
        let wanted: Vec<&str> = [Some(branch), default.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        let got = staging.receive_new(address, &wanted, &mut heads);
        got.await.map_err(words)?;
        if heads.of(branch) != from.as_ref() {
            return Err(MOVED.into());
        }
        let main = default.as_deref().and_then(|name| heads.of(name)).cloned();
        let push = Push {
            staging,
            folder: folder.to_path_buf(),
            address: address.clone(),
            branch: branch.to_owned(),
            commit,
            from,
            commits: Vec::new(),
            count: 0,
            workflows: true,
            runs,
        };
        push.described(main).await.map(Some)
    }

    async fn described(mut self, main: Option<String>) -> Result<Self, Why> {
        self.check_objects(main.as_deref()).await?;
        let range: Vec<String> = [self.commit.clone(), "--not".into()]
            .into_iter()
            .chain(self.from.clone())
            .chain(main.clone())
            .collect();
        let mut count = self.staging.git();
        count.args(["rev-list", "--count"]).args(&range).arg("--");
        self.count = read(count).await?.trim().parse().unwrap_or(0);
        let mut log = self.staging.git();
        log.args(["log", "--no-show-signature", "--no-color", "--no-decorate"])
            .args(["--format=%h %s", &format!("--max-count={MAX_COMMITS}")])
            .args(&range)
            .arg("--");
        self.commits = read(log)
            .await?
            .lines()
            .map(|line| line.chars().take(MAX_SUBJECT).collect())
            .collect();
        self.workflows = self.changes_workflows(main).await;
        Ok(self)
    }

    /// The commit is on top of what the remote has, by objects whose content
    /// was hashed again here. An agent can write the project's objects, and
    /// git takes a pack's word for what is in it: a forged commit could claim
    /// a parent it doesn't have, and the server believes the client that
    /// nothing gets lost.
    async fn check_objects(&self, main: Option<&str>) -> Result<(), Why> {
        let base = self.from.as_deref().or(main);
        let range = |command: &mut tokio::process::Command| {
            command.arg(&self.commit);
            if let Some(base) = base {
                command.arg(format!("^{base}"));
            }
            command.arg("--");
        };
        let mut list = self.staging.git();
        list.args(["rev-list", "--objects", "--no-object-names"]);
        range(&mut list);
        let wanted = read(list).await?;
        if !wanted.is_empty() {
            let pack = self.staging.path("push.pack");
            let mut make = self.staging.git();
            make.stdin(self.staging.input("objects", &wanted).map_err(words)?)
                .args(["pack-objects", "-q", "--stdout"])
                .stdout(std::fs::File::create(&pack).map_err(|_| forged())?);
            if !super::ok_with_output(make).await {
                return Err(forged());
            }
            let pack = std::fs::File::open(&pack).map_err(|_| forged())?;
            let mut index = self.staging.git();
            index.stdin(pack).args(["index-pack", "--stdin"]);
            let said = read(index).await.map_err(|_| forged())?;
            let name = said.trim().rsplit('\t').next().unwrap_or_default();
            let index = self
                .staging
                .git_dir()
                .join(format!("objects/pack/pack-{name}.idx"));
            let mut show = self.staging.git();
            show.stdin(std::fs::File::open(index).map_err(|_| forged())?)
                .arg("show-index");
            let shown = read(show).await?;
            let hashed: BTreeSet<&str> = shown
                .lines()
                .filter_map(|line| line.split(' ').nth(1))
                .collect();
            if !wanted.lines().all(|id| hashed.contains(id)) {
                return Err(forged());
            }
        }
        let Some(from) = &self.from else {
            return Ok(());
        };
        let mut parents = self.staging.git();
        parents.args(["rev-list", "--parents"]);
        range(&mut parents);
        let on_top = read(parents)
            .await?
            .lines()
            .any(|line| line.split(' ').skip(1).any(|parent| parent == from));
        if on_top {
            Ok(())
        } else {
            Err(
                "Nothing was pushed: the remote's branch has commits this one lacks, and Aitvaras \
                 never overwrites them. Fetch, merge origin's branch, and push again."
                    .into(),
            )
        }
    }

    /// Whether the branch's workflows are others than the remote already has,
    /// on this branch or on the default one. Anything unclear counts as a
    /// change.
    async fn changes_workflows(&self, main: Option<String>) -> bool {
        match &self.runs {
            Runs::GitHub => self.changes_actions(main).await,
            Runs::GitLab { custom } => self.changes_gitlab_ci(main, custom.as_deref()).await,
            Runs::Unknown => {
                self.changes_actions(main.clone()).await || self.changes_gitlab_ci(main, None).await
            }
        }
    }

    /// The same for GitLab: its usual file, and with an `include` in it or
    /// another file in its place that one and every YAML file, since any may
    /// be a part.
    async fn changes_gitlab_ci(&self, main: Option<String>, custom: Option<&str>) -> bool {
        let Some(now) = self.root(&self.commit).await else {
            return true;
        };
        let config = |tree: &[Entry]| -> Option<Entry> {
            (tree.iter().find(|entry| entry.name == GITLAB_CI)).cloned()
        };
        let all = custom.is_some()
            || match config(&now) {
                None => false,
                Some(file) if file.mode.starts_with(b"100") => {
                    let text = self.hashed(&file.id, "blob").await;
                    text.is_none_or(|text| text.windows(7).any(|word| word == b"include"))
                }
                Some(_) => true,
            };
        if self.from.is_none() && main.is_none() {
            return config(&now).is_some() || custom.is_some();
        }
        // Of `folder/file@group/project`, the file. Any with its name counts.
        let named = custom.and_then(|path| path.split('@').next()?.rsplit('/').next());
        let named = named.unwrap_or_default().as_bytes();
        for there in self.from.iter().chain(&main) {
            let Some(there) = self.root(there).await else {
                continue;
            };
            let same = config(&there) == config(&now);
            if same && !(all && self.changes_yaml(there, now.clone(), named).await) {
                return false;
            }
        }
        true
    }

    async fn root(&self, commit: &str) -> Option<Vec<Entry>> {
        let text = self.hashed(commit, "commit").await?;
        let line = text.split(|b| *b == b'\n').next()?;
        let root = std::str::from_utf8(line).ok()?.strip_prefix("tree ")?;
        entries(&self.hashed(root, "tree").await?, root.len() / 2)
    }

    /// Whether a YAML file or one with the name `named` differs between two
    /// folders, at any depth. Folders that are the same aren't opened.
    async fn changes_yaml(&self, old: Vec<Entry>, new: Vec<Entry>, named: &[u8]) -> bool {
        let mut left = vec![(old, new)];
        let mut opened = 0;
        while let Some((old, new)) = left.pop() {
            let differs = |one: &Entry, others: &[Entry]| !others.contains(one);
            let names: BTreeSet<&[u8]> = (old.iter().filter(|one| differs(one, &new)))
                .chain(new.iter().filter(|one| differs(one, &old)))
                .map(|one| one.name.as_slice())
                .collect();
            for name in names {
                let lower = name.to_ascii_lowercase();
                let yaml = name == named || lower.ends_with(b".yml") || lower.ends_with(b".yaml");
                let mut pair = [Vec::new(), Vec::new()];
                for (side, inside) in [&old, &new].into_iter().zip(&mut pair) {
                    let Some(entry) = side.iter().find(|entry| entry.name == name) else {
                        continue;
                    };
                    if entry.mode != b"40000" {
                        if yaml {
                            return true;
                        }
                        continue;
                    }
                    opened += 1;
                    let tree = match opened > MAX_FOLDERS {
                        true => None,
                        false => self.hashed(&entry.id, "tree").await,
                    };
                    match tree.and_then(|tree| entries(&tree, entry.id.len() / 2)) {
                        Some(tree) => *inside = tree,
                        None => return true,
                    }
                }
                let [old, new] = pair;
                left.push((old, new));
            }
        }
        false
    }

    async fn changes_actions(&self, main: Option<String>) -> bool {
        let Some(now) = self.workflow_files(&self.commit).await else {
            return true;
        };
        if self.from.is_none() && main.is_none() {
            return !now.is_empty();
        }
        for there in self.from.iter().chain(&main) {
            if self.workflow_files(there).await.as_ref() == Some(&now) {
                return false;
            }
        }
        true
    }

    /// What a commit has of the folders GitHub Actions runs from, by content.
    async fn workflow_files(&self, commit: &str) -> Option<Vec<Entry>> {
        let root = self.root(commit).await?;
        let Some(github) = root.into_iter().find(|entry| entry.name == b".github") else {
            return Some(Vec::new());
        };
        if github.mode != b"40000" {
            // A link or a file in its place.
            return Some(vec![github]);
        }
        let inside = entries(&self.hashed(&github.id, "tree").await?, github.id.len() / 2)?;
        let runs = |entry: &Entry| matches!(entry.name.as_slice(), b"workflows" | b"actions");
        Some(inside.into_iter().filter(runs).collect())
    }

    /// The object's content, if it has this id.
    async fn hashed(&self, id: &str, kind: &str) -> Option<Vec<u8>> {
        let mut show = self.staging.git();
        show.args(["cat-file", kind, id]);
        let out = super::output(show, "cat-file").await.ok()?;
        if !out.status.success() {
            return None;
        }
        let path = self.staging.path("object");
        std::fs::write(&path, &out.stdout).ok()?;
        let mut hash = self.staging.git();
        hash.stdin(std::fs::File::open(&path).ok()?)
            .args(["hash-object", "-t", kind, "--stdin"]);
        (read(hash).await.ok()?.trim() == id).then_some(out.stdout)
    }

    /// Pushes what [`Push::look`] found, unless something moved since.
    pub async fn send(&self, git: &Git, import: Import) -> Result<(), Why> {
        let now = tip(git, &self.folder, &self.branch).await.map_err(why)?;
        if now != self.commit {
            return Err(
                "Nothing was pushed: the branch has moved since this push was prepared. Try again."
                    .into(),
            );
        }
        let heads = self.staging.ask(&self.address).await.map_err(words)?;
        refuse_default(&heads, &self.branch).map_err(why)?;
        if heads.of(&self.branch) != self.from.as_ref() {
            return Err(MOVED.into());
        }
        let mut push = towards(&self.address).await;
        push.arg(format!("--git-dir={}", self.staging.git_dir().display()))
            .args(["-c", "push.followTags=false", "-c", "push.gpgSign=false"])
            .args(super::fetch::PLAIN)
            .args(["-c", "push.recurseSubmodules=no", "-c", "push.pushOption="])
            .args(["push", "--porcelain", "--no-verify", "--no-force"])
            .args(["--no-force-with-lease", "--no-mirror", "--no-tags"])
            .args(["--", self.address.as_str()])
            // No `+`: git refuses what isn't on top of what is there.
            .arg(format!("{}:refs/heads/{}", self.commit, self.branch));
        let done = tokio::time::timeout(TIMEOUT, run_whole(push, "push")).await;
        if let Some(why) = match done {
            Ok(Ok(_)) => None,
            Ok(Err(error)) => Some(refused(error)),
            Err(_) => Some(words(CloneError::Unreachable)),
        } {
            // The connection may have broken off after it arrived.
            let there = self.staging.ask(&self.address).await;
            if !there.is_ok_and(|heads| heads.of(&self.branch) == Some(&self.commit)) {
                return Err(why);
            }
        }
        // Only what the user and the agent see of it here.
        let noted = self
            .staging
            .note_pushed(git, &self.folder, &self.branch, &self.commit, import);
        let _ = noted.await;
        Ok(())
    }
}

const MOVED: &str = "Nothing was pushed: the remote's branch has moved since this push was \
                     prepared. Fetch, look at what is new, and try again.";

/// The commit of `branch`, if it may be pushed.
async fn tip(git: &Git, folder: &Path, branch: &str) -> Result<String, GitError> {
    let repo = git.open(folder).await?;
    repo.may_push(folder, branch).await?;
    repo.commit_of(folder, &format!("refs/heads/{branch}"))
        .await
        .ok_or_else(|| GitError::Refused(format!("The branch {branch} has no commit yet")))
}

/// The remote's own word on its default branch; the project's repository
/// can be wrong about it.
fn refuse_default(heads: &Heads, branch: &str) -> Result<(), GitError> {
    match &heads.default {
        Some(default) if default == branch => Err(is_default(branch)),
        Some(_) => Ok(()),
        None => Err(GitError::Refused(
            "The remote doesn't say which branch is its default one".into(),
        )),
    }
}

/// Why the remote refused, in Aitvaras's words: git's hold the server's.
fn refused(error: GitError) -> Why {
    let GitError::Failed { message, .. } = &error else {
        return why(error);
    };
    let text = message.to_lowercase();
    let says = |parts: &[&str]| parts.iter().any(|part| text.contains(part));
    if says(&["non-fast-forward", "fetch first", "stale info"]) {
        MOVED.into()
    } else if says(&["without `workflow` scope", "workflow` scope"]) {
        "Nothing was pushed: the user's login may not change workflow files.".into()
    } else if says(&["protected branch", "gh006", "gh013", "rule violations"]) {
        "Nothing was pushed: a rule of the repository refuses it, such as one for protected \
         branches or for secrets in the code."
            .into()
    } else if says(&["hook declined", "remote rejected", "push declined"]) {
        "Nothing was pushed: the server refused it.".into()
    } else {
        why(error)
    }
}

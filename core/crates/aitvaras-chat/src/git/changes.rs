//! The Changes view's git: status, diffs, Commit, Discard, Push, and the
//! branch state Archive and Push check.

use std::collections::BTreeSet;
use std::path::Path;

use super::{GitError, Repo, failed, git_with_hooks, literal, output, run};

/// Longest diff returned, in bytes; a longer one is cut and says so.
pub const MAX_DIFF_BYTES: usize = 512 * 1024;

/// Longest commit message, in bytes.
const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// How a file changed against HEAD.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileChange {
    Added,
    Modified,
    Deleted,
    Renamed {
        from: String,
    },
    TypeChanged,
    Untracked,
    /// An unresolved merge conflict.
    Conflicted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    /// Relative to the checkout.
    pub path: String,
    pub change: FileChange,
    /// Some of it is staged.
    pub staged: bool,
}

/// `git status` of one checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// `None` for a detached HEAD.
    pub branch: Option<String>,
    /// `None` before the first commit.
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub files: Vec<ChangedFile>,
}

impl Status {
    pub fn is_clean(&self) -> bool {
        self.files.is_empty()
    }
}

/// What Archive needs to know about a chat's branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchState {
    /// The branch's tip is on a remote-tracking branch.
    pub pushed: bool,
    /// Another local branch contains the tip.
    pub merged: bool,
}

fn parse_status(text: &str) -> Status {
    let mut status = Status::default();
    let mut fields = text.split('\0').peekable();
    while let Some(field) = fields.next() {
        if let Some(header) = field.strip_prefix("# ") {
            let (key, value) = header.split_once(' ').unwrap_or((header, ""));
            match key {
                "branch.oid" if value != "(initial)" => status.head = Some(value.to_owned()),
                "branch.head" if value != "(detached)" => status.branch = Some(value.to_owned()),
                "branch.upstream" => status.upstream = Some(value.to_owned()),
                "branch.ab" => {
                    for part in value.split(' ') {
                        if let Some(n) = part.strip_prefix('+') {
                            status.ahead = n.parse().unwrap_or(0);
                        } else if let Some(n) = part.strip_prefix('-') {
                            status.behind = n.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let Some((kind, rest)) = field.split_once(' ') else {
            continue;
        };
        match kind {
            "?" => status.files.push(ChangedFile {
                path: rest.to_owned(),
                change: FileChange::Untracked,
                staged: false,
            }),
            "1" | "2" | "u" => {
                // `1 XY sub mH mI mW hH hI path`; `2` adds a score before
                // the path and the original path as the next field; `u`
                // has three modes and hashes.
                let skip = match kind {
                    "1" => 7,
                    "2" => 8,
                    _ => 9,
                };
                let parts: Vec<&str> = rest.splitn(skip + 1, ' ').collect();
                let (Some(xy), Some(path)) = (parts.first(), parts.get(skip)) else {
                    continue;
                };
                let mut xy = xy.chars();
                let (x, y) = (xy.next().unwrap_or('.'), xy.next().unwrap_or('.'));
                let change = if kind == "u" {
                    FileChange::Conflicted
                } else if kind == "2" {
                    FileChange::Renamed {
                        from: fields.next().unwrap_or_default().to_owned(),
                    }
                } else {
                    match (x, y) {
                        ('A', _) => FileChange::Added,
                        ('D', _) | (_, 'D') => FileChange::Deleted,
                        ('T', _) | (_, 'T') => FileChange::TypeChanged,
                        _ => FileChange::Modified,
                    }
                };
                status.files.push(ChangedFile {
                    path: (*path).to_owned(),
                    change,
                    staged: x != '.' && kind != "u",
                });
            }
            _ => {}
        }
    }
    status
}

/// Refuses names git wouldn't take as a branch, and ones that read as
/// options.
pub async fn check_branch_name(repo: &Repo, branch: &str) -> Result<(), GitError> {
    if branch.is_empty()
        || branch.starts_with('-')
        || branch.len() > 200
        || !repo
            .succeeds(
                repo.main_checkout(),
                &["check-ref-format", "--branch", branch],
            )
            .await
    {
        return Err(GitError::Refused(format!(
            "{branch:?} isn't a valid branch name."
        )));
    }
    Ok(())
}

impl Repo {
    /// The status of the checkout in `dir`, untracked files one by one.
    pub async fn status(&self, dir: &Path) -> Result<Status, GitError> {
        let text = self
            .read(
                dir,
                &[
                    "status",
                    "--porcelain=v2",
                    "-z",
                    "--branch",
                    "--untracked-files=all",
                ],
                "status",
            )
            .await?;
        Ok(parse_status(&text))
    }

    /// The diff of one file against HEAD (an untracked file against
    /// nothing), at most [`MAX_DIFF_BYTES`]. Never runs external diff or
    /// textconv programs.
    pub async fn diff(&self, dir: &Path, path: &str) -> Result<String, GitError> {
        let status = self.status(dir).await?;
        let file = status
            .files
            .iter()
            .find(|f| f.path == path)
            .ok_or_else(|| GitError::Refused(format!("{path} has no changes.")))?;
        let mut command = self.command(dir);
        command.args(["diff", "--no-ext-diff", "--no-textconv", "--no-color"]);
        match &file.change {
            FileChange::Untracked => {
                literal(path)?;
                command.args(["--no-index", "--", "/dev/null", path]);
            }
            FileChange::Renamed { from } => {
                command
                    .args(["-M", "HEAD", "--"])
                    .arg(literal(from)?)
                    .arg(literal(path)?);
            }
            _ if status.head.is_none() => {
                command.args(["--cached", "--"]).arg(literal(path)?);
            }
            _ => {
                command.args(["HEAD", "--"]).arg(literal(path)?);
            }
        }
        let out = output(command, "diff").await?;
        // `--no-index` exits with 1 when the files differ.
        if !out.status.success() && out.status.code() != Some(1) {
            return Err(failed("diff", &out));
        }
        Ok(cut(&String::from_utf8_lossy(&out.stdout)))
    }

    /// Commits in `dir` with the user's own identity and hooks, and nothing
    /// added to the message. `paths` empty commits every change. Returns
    /// the new commit.
    pub async fn commit(
        &self,
        dir: &Path,
        message: &str,
        paths: &[String],
    ) -> Result<String, GitError> {
        let message = message.trim();
        if message.is_empty() {
            return Err(GitError::Refused("Write a commit message first.".into()));
        }
        if message.len() > MAX_MESSAGE_BYTES || message.contains('\0') {
            return Err(GitError::Refused("The commit message is too long.".into()));
        }
        let specs = specs(paths)?;
        if self.status(dir).await?.is_clean() {
            return Err(GitError::Refused("There's nothing to commit.".into()));
        }
        let mut command = self.command(dir);
        command.args(["add", "-A", "--"]);
        if specs.is_empty() {
            command.arg(".");
        } else {
            command.args(&specs);
        }
        run(command, "add").await?;
        let mut command = self.hooked(dir).await;
        command.args(["commit", "-q", "--cleanup=strip", "-m", message]);
        if !specs.is_empty() {
            command.arg("--").args(&specs);
        }
        run(command, "commit").await?;
        self.commit_of(dir, "HEAD")
            .await
            .ok_or_else(|| GitError::Refused("The commit didn't happen.".into()))
    }

    /// Throws away changes in `dir`: tracked files go back to HEAD,
    /// untracked ones are deleted; ignored files stay. `paths` empty
    /// discards everything. The caller asks first.
    pub async fn discard(&self, dir: &Path, paths: &[String]) -> Result<(), GitError> {
        let status = self.status(dir).await?;
        let wanted: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
        let chosen: Vec<&super::ChangedFile> = status
            .files
            .iter()
            .filter(|f| wanted.is_empty() || wanted.contains(f.path.as_str()))
            .collect();
        if chosen.is_empty() {
            return Err(GitError::Refused("There's nothing to discard.".into()));
        }
        let mut tracked = Vec::new();
        let mut untracked = Vec::new();
        for file in chosen {
            match &file.change {
                FileChange::Untracked => untracked.push(literal(&file.path)?),
                FileChange::Renamed { from } => {
                    tracked.push(literal(from)?);
                    tracked.push(literal(&file.path)?);
                }
                _ => tracked.push(literal(&file.path)?),
            }
        }
        if !tracked.is_empty() {
            let mut command = self.command(dir);
            if status.head.is_some() {
                command.args([
                    "restore",
                    "-q",
                    "--source=HEAD",
                    "--staged",
                    "--worktree",
                    "--",
                ]);
            } else {
                command.args(["rm", "-q", "-r", "-f", "--"]);
            }
            command.args(&tracked);
            run(command, "restore").await?;
        }
        if !untracked.is_empty() {
            let mut command = self.command(dir);
            command.args(["clean", "-q", "-f", "--"]).args(&untracked);
            run(command, "clean").await?;
        }
        Ok(())
    }

    /// Branch names Push never pushes: the remote's default branch, git's
    /// configured default, and `main` and `master`.
    pub async fn protected_branches(&self, dir: &Path) -> BTreeSet<String> {
        let mut names: BTreeSet<String> = ["main", "master"].map(String::from).into();
        if let Ok(head) = self
            .read(
                dir,
                &["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"],
                "symbolic-ref",
            )
            .await
            && let Some(name) = head.strip_prefix("origin/")
        {
            names.insert(name.to_owned());
        }
        if let Ok(name) = self
            .read(dir, &["config", "--get", "init.defaultBranch"], "config")
            .await
            && !name.is_empty()
        {
            names.insert(name);
        }
        names
    }

    /// Pushes `branch`, which must be checked out in `dir`, to the same
    /// name on `origin`: never with force, never a protected branch, never
    /// tags. Runs the user's pre-push hook. Returns git's report.
    pub async fn push(&self, dir: &Path, branch: &str) -> Result<String, GitError> {
        super::check_branch_name(self, branch).await?;
        match self.branch(dir).await {
            Some(current) if current == branch => {}
            Some(current) => {
                return Err(GitError::Refused(format!(
                    "The checkout is on {current} now, not {branch}."
                )));
            }
            None => {
                return Err(GitError::Refused(
                    "The checkout has no branch checked out (detached HEAD).".into(),
                ));
            }
        }
        if self.protected_branches(dir).await.contains(branch) {
            return Err(GitError::Refused(format!(
                "Aitvaras never pushes the default branch ({branch}). Work on a branch of its own."
            )));
        }
        if !self
            .succeeds(dir, &["remote", "get-url", "--push", "origin"])
            .await
        {
            return Err(GitError::Refused(
                "The repository has no remote called origin.".into(),
            ));
        }
        // Without `origin/HEAD` (a repository set up with `remote add`)
        // the remote itself says which branch is its default. A remote
        // that can't be asked is refused (the push would talk to it too);
        // one with no default yet (empty) has none to protect.
        if self
            .commit_of(dir, "refs/remotes/origin/HEAD")
            .await
            .is_none()
        {
            match self.remote_default(dir).await {
                Err(()) => {
                    return Err(GitError::Refused(
                        "origin couldn't say which branch is its default, so Aitvaras doesn't \
                         push to it."
                            .into(),
                    ));
                }
                Ok(Some(default)) if default == branch => {
                    return Err(GitError::Refused(format!(
                        "Aitvaras never pushes the default branch ({branch}). Work on a branch \
                         of its own."
                    )));
                }
                Ok(_) => {}
            }
        }
        let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
        let mut command = self.hooked(dir).await;
        command
            .args([
                "-c",
                "push.followTags=false",
                "-c",
                "push.recurseSubmodules=no",
                "-c",
                "push.gpgSign=false",
                "push",
                "--porcelain",
                "--no-force-with-lease",
                "--set-upstream",
                "origin",
            ])
            .arg(refspec);
        let out = output(command, "push").await?;
        if !out.status.success() {
            return Err(failed("push", &out));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
    }

    /// The branch `origin`'s HEAD points at, asked from the remote; `None`
    /// when it has none (an empty remote), `Err` when it can't be asked.
    async fn remote_default(&self, dir: &Path) -> Result<Option<String>, ()> {
        let out = self
            .read(
                dir,
                &["ls-remote", "--symref", "origin", "HEAD"],
                "ls-remote",
            )
            .await
            .map_err(|_| ())?;
        Ok(out
            .lines()
            .find_map(|line| line.strip_prefix("ref: refs/heads/"))
            .and_then(|rest| rest.split('\t').next())
            .map(str::to_owned))
    }

    /// Whether `branch`'s tip is on a remote or in another local branch.
    pub async fn branch_state(&self, branch: &str) -> Result<BranchState, GitError> {
        let dir = self.main_checkout().to_path_buf();
        let tip = self
            .commit_of(&dir, &format!("refs/heads/{branch}"))
            .await
            .ok_or_else(|| GitError::Refused(format!("The branch {branch} isn't there.")))?;
        let refs = self
            .read(
                &dir,
                &[
                    "for-each-ref",
                    "--format=%(refname)",
                    "--contains",
                    &tip,
                    "refs/heads",
                    "refs/remotes",
                ],
                "for-each-ref",
            )
            .await?;
        let own = format!("refs/heads/{branch}");
        let mut state = BranchState {
            pushed: false,
            merged: false,
        };
        for name in refs.lines().filter(|r| *r != own) {
            if name.starts_with("refs/remotes/") {
                if !name.ends_with("/HEAD") {
                    state.pushed = true;
                }
            } else {
                state.merged = true;
            }
        }
        Ok(state)
    }

    /// Where the hooks Commit and Push would run come from, when that is
    /// inside a working tree; `None` when they run.
    ///
    /// Agents can write every working tree (their sandbox), so hooks from
    /// there (a relative `core.hooksPath` such as `.husky/_`) would run
    /// their code outside the sandbox. Hooks in the repository's own git
    /// folder, or in a folder the user configured outside the working
    /// trees, run as `git` would run them.
    pub async fn hooks_skipped(&self, dir: &Path) -> Option<std::path::PathBuf> {
        let mut command = git_with_hooks(dir);
        command.args(["rev-parse", "--path-format=absolute", "--git-path", "hooks"]);
        let Ok(hooks) = run(command, "rev-parse").await else {
            // Unknown: don't run them.
            return Some(dir.join(".git/hooks"));
        };
        let hooks = std::path::PathBuf::from(hooks);
        let resolved = super::canonical(&hooks);
        let common = self.common();
        let in_git_folder = hooks.starts_with(common) && resolved.starts_with(common);
        if in_git_folder {
            return None;
        }
        let trees = [self.top().to_path_buf(), super::canonical(dir)];
        let inside = |path: &Path| trees.iter().any(|tree| path.starts_with(tree));
        (inside(&hooks) || inside(&resolved)).then_some(hooks)
    }

    /// `git` for Commit and Push: with the repository's hooks, unless
    /// [`Self::hooks_skipped`].
    async fn hooked(&self, dir: &Path) -> tokio::process::Command {
        if self.hooks_skipped(dir).await.is_some() {
            self.command(dir)
        } else {
            git_with_hooks(dir)
        }
    }

    /// Takes the last commit off HEAD in `dir` and keeps its changes in
    /// the working tree: the work-in-progress commit a Move carried.
    pub async fn uncommit_last(&self, dir: &Path) -> Result<(), GitError> {
        self.read(dir, &["reset", "-q", "--mixed", "HEAD~1", "--"], "reset")
            .await
            .map(|_| ())
    }

    /// Whether `ancestor` is an ancestor of (or the same as) `of`.
    pub async fn is_ancestor(&self, dir: &Path, ancestor: &str, of: &str) -> bool {
        !ancestor.starts_with('-')
            && !of.starts_with('-')
            && self
                .succeeds(dir, &["merge-base", "--is-ancestor", ancestor, of])
                .await
    }

    /// The best common ancestor of two commits.
    pub async fn merge_base(&self, dir: &Path, a: &str, b: &str) -> Option<String> {
        if a.starts_with('-') || b.starts_with('-') {
            return None;
        }
        self.read(dir, &["merge-base", a, b], "merge-base")
            .await
            .ok()
            .filter(|oid| super::object_id(oid))
    }

    /// Subjects of the commits on HEAD in `dir` that `base` lacks, newest
    /// first, at most `max`.
    pub async fn subjects_since(
        &self,
        dir: &Path,
        base: &str,
        max: usize,
    ) -> Result<Vec<String>, GitError> {
        if base.starts_with('-') {
            return Ok(Vec::new());
        }
        let text = self
            .read(
                dir,
                &[
                    "log",
                    "--no-show-signature",
                    "--format=%s",
                    &format!("--max-count={max}"),
                    &format!("{base}..HEAD"),
                ],
                "log",
            )
            .await?;
        Ok(text.lines().map(str::to_owned).collect())
    }
}

fn specs(paths: &[String]) -> Result<Vec<String>, GitError> {
    paths.iter().map(|p| literal(p)).collect()
}

fn cut(text: &str) -> String {
    if text.len() <= MAX_DIFF_BYTES {
        return text.to_owned();
    }
    let mut end = MAX_DIFF_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n… (diff cut at {} KB)\n",
        &text[..end],
        MAX_DIFF_BYTES / 1024
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_v2_parses() {
        let text = "# branch.oid 1111111111111111111111111111111111111111\0\
                    # branch.head aitvaras/chat-ab12cd34\0\
                    # branch.upstream origin/aitvaras/chat-ab12cd34\0\
                    # branch.ab +2 -1\0\
                    1 .M N... 100644 100644 100644 aaaa bbbb src/with space.rs\0\
                    1 A. N... 000000 100644 100644 0000 bbbb new.rs\0\
                    1 .D N... 100644 100644 000000 aaaa aaaa gone.rs\0\
                    2 R. N... 100644 100644 100644 aaaa aaaa R100 to.rs\0from.rs\0\
                    u UU N... 100644 100644 100644 100644 a b c both.rs\0\
                    ? notes.txt\0";
        let status = parse_status(text);
        assert_eq!(status.branch.as_deref(), Some("aitvaras/chat-ab12cd34"));
        assert_eq!((status.ahead, status.behind), (2, 1));
        let summary: Vec<(&str, &FileChange, bool)> = status
            .files
            .iter()
            .map(|f| (f.path.as_str(), &f.change, f.staged))
            .collect();
        assert_eq!(
            summary,
            [
                ("src/with space.rs", &FileChange::Modified, false),
                ("new.rs", &FileChange::Added, true),
                ("gone.rs", &FileChange::Deleted, false),
                (
                    "to.rs",
                    &FileChange::Renamed {
                        from: "from.rs".into()
                    },
                    true
                ),
                ("both.rs", &FileChange::Conflicted, false),
                ("notes.txt", &FileChange::Untracked, false),
            ]
        );
    }

    #[test]
    fn a_fresh_repository_has_no_head() {
        let status = parse_status("# branch.oid (initial)\0# branch.head main\0");
        assert_eq!(status.head, None);
        assert_eq!(status.branch.as_deref(), Some("main"));
    }

    #[test]
    fn long_diffs_are_cut_on_a_character() {
        let text = "é".repeat(MAX_DIFF_BYTES);
        let cut = cut(&text);
        assert!(cut.len() < text.len());
        assert!(cut.ends_with("KB)\n"));
    }
}

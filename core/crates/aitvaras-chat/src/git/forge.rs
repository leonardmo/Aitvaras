//! Pull and merge requests through the installed, signed-in `gh` or
//! `glab`. Aitvaras stores no forge tokens; the CLI uses its own login.

use std::path::{Path, PathBuf};

use tokio::process::Command;

use super::{GitError, Repo, failed, in_its_folder, output};

/// Longest title and description, in bytes.
const MAX_TITLE_BYTES: usize = 256;
const MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ForgeKind {
    GitHub,
    GitLab,
}

impl ForgeKind {
    pub fn cli(self) -> &'static str {
        match self {
            ForgeKind::GitHub => "gh",
            ForgeKind::GitLab => "glab",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            ForgeKind::GitHub => "GitHub",
            ForgeKind::GitLab => "GitLab",
        }
    }

    /// What it calls a pull request.
    pub fn request(self) -> &'static str {
        match self {
            ForgeKind::GitHub => "pull request",
            ForgeKind::GitLab => "merge request",
        }
    }
}

/// A request to open, as the preview card shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequest {
    pub title: String,
    pub description: String,
    /// The branch it merges into.
    pub base: String,
    /// The branch it merges from.
    pub head: String,
    pub draft: bool,
}

/// Where the forge CLIs are. Tests point them at fakes.
#[derive(Clone, Debug)]
pub struct Forge {
    pub gh: PathBuf,
    pub glab: PathBuf,
}

impl Default for Forge {
    fn default() -> Self {
        Forge {
            gh: PathBuf::from("gh"),
            glab: PathBuf::from("glab"),
        }
    }
}

impl Forge {
    /// The forge `origin` points at, judged by its host name.
    pub async fn kind(&self, repo: &Repo, dir: &Path) -> Option<ForgeKind> {
        let url = repo
            .read(dir, &["remote", "get-url", "origin"], "remote")
            .await
            .ok()?;
        let host = host_of(&url)?.to_ascii_lowercase();
        if host == "github.com" || host.ends_with(".github.com") || host.contains("github") {
            Some(ForgeKind::GitHub)
        } else if host.contains("gitlab") {
            Some(ForgeKind::GitLab)
        } else {
            None
        }
    }

    /// Opens the request with the forge's CLI from `dir`. The branch must
    /// already be pushed. Returns the request's URL as the CLI prints it.
    pub async fn create(
        &self,
        kind: ForgeKind,
        dir: &Path,
        request: &PullRequest,
    ) -> Result<String, GitError> {
        let title = request.title.trim();
        if title.is_empty() || title.len() > MAX_TITLE_BYTES || title.contains(['\n', '\0']) {
            return Err(GitError::Refused("The title must be one line.".into()));
        }
        if request.description.len() > MAX_BODY_BYTES || request.description.contains('\0') {
            return Err(GitError::Refused("The description is too long.".into()));
        }
        for branch in [&request.base, &request.head] {
            if branch.is_empty() || branch.starts_with('-') || branch.contains(char::is_whitespace)
            {
                return Err(GitError::Refused(format!(
                    "{branch:?} isn't a branch name."
                )));
            }
        }
        let mut command = match kind {
            ForgeKind::GitHub => {
                let mut command = Command::new(&self.gh);
                command
                    .args(["pr", "create"])
                    .arg(format!("--title={title}"))
                    .arg(format!("--body={}", request.description))
                    .arg(format!("--base={}", request.base))
                    .arg(format!("--head={}", request.head));
                if request.draft {
                    command.arg("--draft");
                }
                command
                    .env("GH_PROMPT_DISABLED", "1")
                    .env("GH_NO_UPDATE_NOTIFIER", "1");
                command
            }
            ForgeKind::GitLab => {
                let mut command = Command::new(&self.glab);
                command
                    .args(["mr", "create", "--yes", "--no-editor"])
                    .arg(format!("--title={title}"))
                    .arg(format!("--description={}", request.description))
                    .arg(format!("--target-branch={}", request.base))
                    .arg(format!("--source-branch={}", request.head));
                if request.draft {
                    command.arg("--draft");
                }
                command.env("NO_PROMPT", "1").env("GLAB_NO_PROMPT", "1");
                command
            }
        };
        in_its_folder(&mut command)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("NO_COLOR", "1")
            // Another repository than the folder's.
            .env_remove("GH_REPO")
            .env_remove("GITLAB_REPO")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        let out = output(command, kind.cli())
            .await
            .map_err(|error| match error {
                GitError::Missing => GitError::Refused(format!(
                    "{} isn't installed on this device. Install it and sign in to open requests.",
                    kind.cli()
                )),
                other => other,
            })?;
        if !out.status.success() {
            return Err(failed(kind.cli(), &out));
        }
        let printed = String::from_utf8_lossy(&out.stdout);
        Ok(printed
            .lines()
            .rev()
            .find(|line| line.trim_start().starts_with("https://"))
            .unwrap_or_else(|| printed.trim())
            .trim()
            .to_owned())
    }
}

/// The host of a remote URL, `https://host/…` or `user@host:path`.
fn host_of(url: &str) -> Option<String> {
    if let Ok(parsed) = url::Url::parse(url) {
        return parsed.host_str().map(str::to_owned);
    }
    let (before, _) = url.split_once(':')?;
    Some(before.rsplit('@').next()?.to_owned()).filter(|h| !h.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_of_remote_urls() {
        assert_eq!(
            host_of("https://github.com/o/r.git").as_deref(),
            Some("github.com")
        );
        assert_eq!(
            host_of("user@forge.invalid:o/r.git").as_deref(),
            Some("forge.invalid")
        );
        assert_eq!(
            host_of("ssh://gitlab.example.org/o/r").as_deref(),
            Some("gitlab.example.org")
        );
        assert_eq!(host_of("/srv/repo.git"), None);
    }
}

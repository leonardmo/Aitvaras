//! The user's own `gh`, asked for one address at a time (#686).
//!
//! Every request is `gh api` with a path built here from checked parts, so
//! no word of an agent's is ever an option, an address or a command. `gh`
//! signs in with its own login; Aitvaras never sees the token, and none of
//! its environment is passed on (D13).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use aitvaras_agents::login::{LoginCli, locate};
use aitvaras_sandbox::disclaim::{Environment, disclaim};
use aitvaras_sandbox::spawn::default_signals;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::git::RepoAddress;

const TIMEOUT: Duration = Duration::from_secs(60);
/// The most kept of one answer, in bytes. Of a longer log its end counts.
const MAX: usize = 16 * 1024 * 1024;

/// What `gh` needs of Aitvaras's environment: where its settings and login
/// are and the way to the network. No tokens: `GH_TOKEN` would take the place of
/// the user's sign-in.
const PASSED: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "GH_CONFIG_DIR",
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

/// A repository on GitHub, in lower case: GitHub ignores the case.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Repository {
    host: String,
    owner: String,
    name: String,
}

impl Repository {
    fn new(host: &str, owner: &str, name: &str) -> Option<Self> {
        let host = match host.to_ascii_lowercase().as_str() {
            "ssh.github.com" | "www.github.com" => "github.com".to_owned(),
            host => host.to_owned(),
        };
        let word = |text: &str, more: &[u8], max: usize| {
            (1..=max).contains(&text.len())
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || more.contains(&b))
        };
        let owner_ok = word(owner, b"-_", 100) && !owner.starts_with('-');
        let name_ok = word(name, b"-_.", 100) && !matches!(name, "." | "..");
        (owner_ok && name_ok && is_github(&host)).then(|| Repository {
            host,
            owner: owner.to_ascii_lowercase(),
            name: name.to_ascii_lowercase(),
        })
    }

    /// The repository a remote's address names; `None` when it isn't on
    /// GitHub.
    pub fn at(address: &RepoAddress) -> Option<Self> {
        let path = match url::Url::parse(address.as_str()) {
            Ok(url) => url.path().to_owned(),
            Err(_) => address.as_str().split_once(':')?.1.to_owned(),
        };
        let path = path.trim_matches('/');
        let (owner, name) = path.split_once('/')?;
        Self::new(
            address.host(),
            owner,
            name.strip_suffix(".git").unwrap_or(name),
        )
    }

    /// `owner/name` on github.com, or a full address.
    pub fn parse(text: &str) -> Option<Self> {
        match text.split_once('/') {
            Some((owner, name)) if !text.contains(':') && !name.contains('/') => {
                Self::new("github.com", owner, name)
            }
            _ => Self::at(&RepoAddress::parse(text)?),
        }
    }

    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// The path of `rest` in it, such as `pulls/7`.
    pub fn path(&self, rest: &str) -> String {
        let end = if rest.is_empty() { "" } else { "/" };
        format!("repos/{}/{}{end}{rest}", self.owner, self.name)
    }
}

impl std::fmt::Display for Repository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}/{}", self.host, self.owner, self.name)
    }
}

/// `github.com` and companies' own servers, which name it. Another host is
/// never asked: `gh` has no login there anyway. Nor is a name from the user's
/// SSH settings (`github.com-work`, `work.github.com`), which only SSH knows.
fn is_github(host: &str) -> bool {
    let real = host
        .rsplit_once('.')
        .is_some_and(|(_, last)| !last.is_empty() && last.bytes().all(|b| b.is_ascii_alphabetic()));
    let real = real && !host.ends_with(".github.com");
    real && (host == "github.com" || host.ends_with(".ghe.com") || host.contains("github"))
}

/// Where `gh` is. Tests point it at a stand-in.
#[derive(Clone, Debug, Default)]
pub struct Gh {
    program: Option<PathBuf>,
    /// More variables, for the stand-in.
    env: Vec<(String, String)>,
}

/// One call of `gh api`.
struct Request<'a> {
    method: &'static str,
    address: &'a str,
    accept: &'a str,
    /// Logs have colours, which `gh` prints only when told to.
    escapes: bool,
    body: Option<&'a str>,
}

/// Why there is no answer, for the agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The repository has no such thing, or the login may not see it.
    NotFound,
    /// The user's plan doesn't have it, such as rules in a private repository.
    NotInPlan,
    Other(String),
}

impl Refused {
    pub fn words(self) -> String {
        match self {
            Refused::NotFound => {
                "GitHub doesn't show this. It doesn't exist, or the user's login may not see it."
                    .into()
            }
            Refused::NotInPlan => "GitHub doesn't offer this in the user's plan.".into(),
            Refused::Other(why) => why,
        }
    }
}

impl Gh {
    pub fn at(program: PathBuf, env: Vec<(String, String)>) -> Self {
        Gh {
            program: Some(program),
            env,
        }
    }

    /// The program, unless it lies where the agent of `folder` writes.
    fn program(&self, folder: &Path) -> Result<PathBuf, Refused> {
        let found = self.program.clone().or_else(|| {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let path = std::env::var("PATH").ok();
            locate(LoginCli::GitHub, path.as_deref(), home.as_deref())
        });
        found
            .filter(|program| {
                let folder = crate::git::canonical(folder);
                !crate::git::canonical(program).starts_with(&folder)
                    && !program.starts_with(&folder)
            })
            .ok_or_else(|| {
                Refused::Other(
                    "GitHub's command line tool (gh) isn't installed on this device. The user can \
                     install it from cli.github.com and sign in with `gh auth login`."
                        .into(),
                )
            })
    }

    /// Sends `body` to `path` (from [`Repository::path`]). With a refusal comes
    /// whether it is certain that nothing happened.
    pub async fn send(
        &self,
        folder: &Path,
        repository: &Repository,
        method: &'static str,
        path: &str,
        accept: &str,
        body: &str,
    ) -> Result<Vec<u8>, (Refused, bool)> {
        let program = self.program(folder).map_err(|refused| (refused, true))?;
        let request = Request {
            method,
            address: path,
            accept,
            escapes: false,
            body: Some(body),
        };
        let answer = self.call(&program, repository, request).await;
        answer
            .map_err(|refused| (refused, false))?
            .map_err(|(code, said)| {
                // GitHub answered no, or `gh` had no login to ask with.
                let no = said.contains("(HTTP 4") || code == Some(4);
                (why(code, &said), no)
            })
    }

    /// GETs `path` (from [`Repository::path`]) with `query`, as `accept`.
    pub async fn get(
        &self,
        folder: &Path,
        repository: &Repository,
        path: &str,
        query: &[(&str, &str)],
        accept: &str,
    ) -> Result<Vec<u8>, Refused> {
        let mut address = path.to_owned();
        if !query.is_empty() {
            let mut text = url::form_urlencoded::Serializer::new(String::new());
            text.extend_pairs(query);
            address.push('?');
            address.push_str(&text.finish());
        }
        let program = self.program(folder)?;
        let request = |escapes| Request {
            method: "GET",
            address: &address,
            accept,
            escapes,
            body: None,
        };
        match self.call(&program, repository, request(false)).await? {
            // Most logs have colours, which `gh` prints only when told to.
            // Older versions don't know the flag, so it isn't always there.
            Err((_, said)) if said.contains("--allow-escape-sequences") => {
                self.call(&program, repository, request(true)).await?
            }
            answer => answer,
        }
        .map_err(|(code, said)| why(code, &said))
    }

    /// One run of `gh`. The inner error is its exit code and what it said.
    async fn call(
        &self,
        program: &Path,
        repository: &Repository,
        request: Request<'_>,
    ) -> Result<Result<Vec<u8>, (Option<i32>, String)>, Refused> {
        let mut command = Command::new(program);
        command
            .env_clear()
            .envs(std::env::vars().filter(|(key, _)| PASSED.contains(&key.as_str())))
            .envs([
                ("GH_PROMPT_DISABLED", "1"),
                ("GH_NO_UPDATE_NOTIFIER", "1"),
                ("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1"),
                ("GH_PAGER", "cat"),
                ("NO_COLOR", "1"),
                ("LC_ALL", "C"),
            ])
            .envs(self.env.iter().cloned())
            // Not in the project, where a repository could speak for itself.
            .current_dir("/")
            .args(["api", &format!("--method={}", request.method)])
            .arg(format!("--hostname={}", repository.host))
            .arg(format!("--header=Accept: {}", request.accept))
            .args(request.escapes.then_some("--allow-escape-sequences"))
            .args(request.body.map(|_| "--input=-"))
            .args(["--", request.address])
            .stdin(match request.body {
                Some(_) => Stdio::piped(),
                None => Stdio::null(),
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        default_signals(command.as_std_mut());
        let mut child = disclaim(command.as_std_mut(), Environment::Cleared)
            .and_then(|()| command.spawn())
            .map_err(|_| {
                Refused::Other(
                    "GitHub's command line tool (gh) doesn't start on this device.".into(),
                )
            })?;
        let (stdin, stdout, stderr) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let work = async {
            let write = async {
                if let (Some(mut stdin), Some(body)) = (stdin, request.body) {
                    let _ = stdin.write_all(body.as_bytes()).await;
                }
            };
            let (out, err, ()) = tokio::join!(tail(stdout, MAX), tail(stderr, 8192), write);
            (child.wait().await, out, err)
        };
        let Ok((status, out, err)) = tokio::time::timeout(TIMEOUT, work).await else {
            return Err(Refused::Other("GitHub didn't answer in time.".into()));
        };
        match status {
            Ok(status) if status.success() => Ok(Ok(out)),
            Ok(status) => {
                let said = String::from_utf8_lossy(&err).into_owned();
                Ok(Err((status.code(), said)))
            }
            Err(_) => Ok(Err((None, String::new()))),
        }
    }
}

/// The end of a stream, at most `max` bytes.
async fn tail(stream: Option<impl tokio::io::AsyncRead + Unpin>, max: usize) -> Vec<u8> {
    let mut kept = Vec::new();
    let Some(mut stream) = stream else {
        return kept;
    };
    let mut chunk = vec![0; 64 * 1024];
    while let Ok(n @ 1..) = stream.read(&mut chunk).await {
        kept.extend_from_slice(&chunk[..n]);
        // Not at each chunk: moving the rest takes a while.
        if kept.len() > 2 * max {
            kept.drain(..kept.len() - max);
        }
    }
    let over = kept.len().saturating_sub(max);
    kept.drain(..over);
    kept
}

/// What `gh` said, in Aitvaras's words: its own may hold anything.
fn why(code: Option<i32>, said: &str) -> Refused {
    let text = said.to_ascii_lowercase();
    let says = |parts: &[&str]| parts.iter().any(|part| text.contains(part));
    let words = if code == Some(4) || says(&["gh auth login", "http 401", "bad credentials"]) {
        "The user isn't signed in to GitHub on this device. They can sign in with `gh auth login`."
    } else if says(&["rate limit", "http 429"]) {
        "GitHub allows no more requests for now. Try again later."
    } else if says(&["http 404", "http 410", "http 451"]) {
        return Refused::NotFound;
    } else if says(&["http 406"]) {
        "This is too long for GitHub to show. Fetch the branch and read it with git."
    } else if says(&["http 403"]) && says(&["upgrade to github"]) {
        return Refused::NotInPlan;
    } else if says(&["http 403", "saml", "sso"]) {
        "GitHub doesn't let the user's login do this."
    } else if says(&["http 422"]) {
        "GitHub refuses it as it is, such as a comment on a line the changes don't show."
    } else if says(&["http 5"]) {
        "GitHub has a problem of its own. Try again later."
    } else if says(&[
        "error connecting",
        "dial tcp",
        "no such host",
        "timeout",
        "unreachable",
    ]) {
        "GitHub can't be reached from this device."
    } else {
        "GitHub's command line tool (gh) gave no answer."
    };
    Refused::Other(words.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = "github.com";

    #[test]
    fn only_a_repository_on_github_is_one() {
        for (text, is) in [
            ("alex/site", "github.com/alex/site"),
            ("Alex/Site", "github.com/alex/site"),
            ("https://github.com/alex/site.git", "github.com/alex/site"),
            (&format!("git@{HOST}:alex/site.git"), "github.com/alex/site"),
            (
                &format!("ssh://git@ssh.{HOST}:443/alex/site.git"),
                "github.com/alex/site",
            ),
            (
                "https://github.example.com/team/x.y",
                "github.example.com/team/x.y",
            ),
        ] {
            assert_eq!(Repository::parse(text).unwrap().to_string(), is, "{text}");
        }
        for bad in [
            "",
            "site",
            "/site",
            "alex/",
            "alex/..",
            "alex/.",
            "alex/site/../../user",
            "alex/site?x=1",
            "alex/site#x",
            "alex/%2e%2e",
            "-alex/site",
            "--hostname=evil.example/x",
            "alex/si te",
            "alex/site\n",
            "{owner}/{repo}",
            "https://github.com/alex/site/pulls",
            "https://gitlab.example.org/alex/site",
            "ssh://git@github.com-work/alex/site",
            "ssh://git@github-work/alex/site",
            "ssh://git@work.github.com/alex/site",
            "ssh://git@work.github.com./alex/site",
            "https://evil.example/alex/site",
            "ext::sh -c touch% x",
            "file:///home/user/site",
        ] {
            assert_eq!(Repository::parse(bad), None, "{bad:?}");
        }
    }

    /// A token or an address in what `gh` prints goes nowhere.
    #[test]
    fn what_gh_says_is_never_passed_on() {
        let secret = ["gh", "o_", "0123456789abcdefghijABCDEFGHIJ012345"].concat();
        for (code, said) in [
            (Some(1), "HTTP 401"),
            (Some(4), "To get started, run: gh auth login"),
            (Some(1), "HTTP 502"),
            (Some(1), "something new"),
            (None, ""),
        ] {
            let words = why(code, &format!("{said} {secret}")).words();
            assert!(!words.contains(&secret), "{words}");
            assert_eq!(
                words.contains("gh auth login"),
                said.contains("401") || code == Some(4)
            );
        }
        assert_eq!(why(Some(1), "gh: Not Found (HTTP 404)"), Refused::NotFound);
        let plan = "gh: Upgrade to GitHub Pro or make this repository public to enable this \
                    feature. (HTTP 403)";
        assert_eq!(why(Some(1), plan), Refused::NotInPlan);
    }

    #[tokio::test]
    async fn of_a_long_answer_the_end_stays() {
        let long: Vec<u8> = (0..300_000u32).map(|n| (n % 251) as u8).collect();
        let kept = tail(Some(&long[..]), 1000).await;
        assert_eq!(kept, long[long.len() - 1000..]);
        assert_eq!(tail(Some(&b"short"[..]), 1000).await, b"short");
    }
}

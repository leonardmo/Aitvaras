//! The user's own `gh` or `glab`, asked for one address at a time (#686).
//!
//! Every request is `gh api` or `glab api` with a path built here from checked
//! parts, so no word of an agent's is ever an option, an address or a command.
//! The program signs in with its own login; Aitvaras never sees the token, and
//! none of its environment is passed on (D13).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use aitvaras_agents::login::{LoginCli, locate};
use aitvaras_sandbox::disclaim::{Environment, disclaim};
use aitvaras_sandbox::spawn::default_signals;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::git::{ForgeKind, RepoAddress};

const TIMEOUT: Duration = Duration::from_secs(60);
/// The most kept of one answer, in bytes. Of a longer log its end counts.
const MAX: usize = 16 * 1024 * 1024;

/// What the two need of Aitvaras's environment: where their settings and login
/// are and the way to the network. No tokens: `GH_TOKEN` or `GITLAB_TOKEN`
/// would take the place of the user's sign-in.
const PASSED: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "GH_CONFIG_DIR",
    "GLAB_CONFIG_DIR",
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

/// A repository on GitHub or GitLab, in lower case: both ignore the case.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Repository {
    forge: ForgeKind,
    host: String,
    /// On GitLab also groups in groups: `team/apps`.
    owner: String,
    name: String,
}

impl Repository {
    /// `path`: `owner/name`, without `.git`.
    fn new(host: &str, path: &str) -> Option<Self> {
        let host = match host.to_ascii_lowercase().as_str() {
            "ssh.github.com" | "www.github.com" => "github.com".to_owned(),
            "altssh.gitlab.com" | "www.gitlab.com" => "gitlab.com".to_owned(),
            host => host.to_owned(),
        };
        let forge = forge_of(&host)?;
        let (owner, name) = path.rsplit_once('/')?;
        let word = |text: &str, more: &[u8], max: usize| {
            (1..=max).contains(&text.len())
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || more.contains(&b))
        };
        let dots = |text: &str| matches!(text, "." | "..");
        let ok = match forge {
            ForgeKind::GitHub => {
                let owner_ok = word(owner, b"-_", 100) && !owner.starts_with('-');
                owner_ok && word(name, b"-_.", 100) && !dots(name)
            }
            // A part never starts with a dash: `/-/` is where its pages begin.
            ForgeKind::GitLab => {
                path.len() <= 1000
                    && path.split('/').all(|part| {
                        word(part, b"-_.", 255) && !dots(part) && !part.starts_with('-')
                    })
            }
        };
        ok.then(|| Repository {
            forge,
            host,
            owner: owner.to_ascii_lowercase(),
            name: name.to_ascii_lowercase(),
        })
    }

    /// The repository a remote's address names; `None` when it isn't on
    /// GitHub or GitLab.
    pub fn at(address: &RepoAddress) -> Option<Self> {
        let (path, port) = match url::Url::parse(address.as_str()) {
            Ok(url) => (url.path().to_owned(), url.port()),
            Err(_) => (address.as_str().split_once(':')?.1.to_owned(), None),
        };
        let path = path.trim_matches('/');
        let found = Self::new(address.host(), path.strip_suffix(".git").unwrap_or(path))?;
        // `glab` would ask the host's usual port, where something else may be.
        let elsewhere = port.is_some() && address.as_str().starts_with("http");
        (found.forge == ForgeKind::GitHub || !elsewhere).then_some(found)
    }

    /// `owner/name` on github.com, a full address, or one as [`Display`]
    /// writes it. The same text is always the same repository, so a card and
    /// what runs after it can't mean two.
    ///
    /// [`Display`]: std::fmt::Display
    pub fn parse(text: &str) -> Option<Self> {
        if text.contains(':') {
            return Self::at(&RepoAddress::parse(text)?);
        }
        let (first, rest) = text.split_once('/')?;
        if rest.contains('/') {
            Self::new(first, rest)
        } else {
            Self::new("github.com", text)
        }
    }

    pub fn forge(&self) -> ForgeKind {
        self.forge
    }

    /// Another one on the same host.
    pub fn beside(&self, full_name: &str) -> Option<Self> {
        Self::new(&self.host, full_name)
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
        match self.forge {
            ForgeKind::GitHub => format!("repos/{}/{}{end}{rest}", self.owner, self.name),
            // One part of the path, so its slashes are written out.
            ForgeKind::GitLab => {
                let name = self.full_name().replace('/', "%2F");
                format!("projects/{name}{end}{rest}")
            }
        }
    }
}

impl std::fmt::Display for Repository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}/{}", self.host, self.owner, self.name)
    }
}

/// `github.com`, `gitlab.com` and companies' own servers, which name it.
/// Another host is never asked: the user has no login there anyway. Nor is a
/// name from their SSH settings (`github.com-work`, `work.github.com`), which
/// only SSH knows.
fn forge_of(host: &str) -> Option<ForgeKind> {
    let real = host
        .rsplit_once('.')
        .is_some_and(|(_, last)| !last.is_empty() && last.bytes().all(|b| b.is_ascii_alphabetic()));
    if !real || host.ends_with(".github.com") || host.ends_with(".gitlab.com") {
        return None;
    }
    if host.ends_with(".ghe.com") || host.contains("github") {
        Some(ForgeKind::GitHub)
    } else {
        host.contains("gitlab").then_some(ForgeKind::GitLab)
    }
}

/// Where `gh` and `glab` are. Tests point them at stand-ins.
#[derive(Clone, Debug, Default)]
pub struct Gh {
    program: Option<PathBuf>,
    glab: Option<PathBuf>,
    /// More variables, for the stand-ins.
    env: Vec<(String, String)>,
}

/// One call of `gh api` or `glab api`, which take the same options.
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
    pub fn words(self, forge: ForgeKind) -> String {
        match self {
            Refused::NotFound => format!(
                "{} doesn't show this. It doesn't exist, or the user's login may not see it.",
                forge.title()
            ),
            Refused::NotInPlan => "GitHub doesn't offer this in the user's plan.".into(),
            Refused::Other(why) => why,
        }
    }

    pub(super) fn words_on_gitlab(self) -> String {
        self.words(ForgeKind::GitLab)
    }
}

impl Gh {
    pub fn at(program: PathBuf, env: Vec<(String, String)>) -> Self {
        Gh {
            program: Some(program),
            glab: None,
            env,
        }
    }

    pub fn with_glab(self, program: PathBuf) -> Self {
        Gh {
            glab: Some(program),
            ..self
        }
    }

    /// The program, unless it lies where the agent of `folder` writes.
    fn program(&self, forge: ForgeKind, folder: &Path) -> Result<PathBuf, Refused> {
        let (given, cli) = match forge {
            ForgeKind::GitHub => (&self.program, LoginCli::GitHub),
            ForgeKind::GitLab => (&self.glab, LoginCli::GitLab),
        };
        let found = given.clone().or_else(|| {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let path = std::env::var("PATH").ok();
            locate(cli, path.as_deref(), home.as_deref())
        });
        found
            .filter(|program| {
                let folder = crate::git::canonical(folder);
                !crate::git::canonical(program).starts_with(&folder)
                    && !program.starts_with(&folder)
            })
            .ok_or_else(|| {
                let (title, name) = (forge.title(), forge.cli());
                Refused::Other(format!(
                    "{title}'s command line tool ({name}) isn't installed on this device. The \
                     user can install it ({}) and sign in with `{name} auth login`.",
                    cli.install_docs()
                ))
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
        let forge = repository.forge;
        let program = (self.program(forge, folder)).map_err(|refused| (refused, true))?;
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
                // It answered no, or there was no login to ask with.
                let no = match forge {
                    ForgeKind::GitHub => said.contains("(HTTP 4") || code == Some(4),
                    // `map[…]`: an answer that names the wrong field.
                    ForgeKind::GitLab => said.contains("HTTP 4") || said.contains("glab: map["),
                };
                (why(forge, code, &said), no)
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
        let program = self.program(repository.forge, folder)?;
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
        .map_err(|(code, said)| why(repository.forge, code, &said))
    }

    /// One run of it. The inner error is its exit code and what it said.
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
                ("NO_PROMPT", "1"),
                ("GLAB_NO_PROMPT", "1"),
                ("GLAB_CHECK_UPDATE", "false"),
                ("GLAB_SEND_TELEMETRY", "false"),
                ("PAGER", "cat"),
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
            // `gh` says so itself, and older versions of `glab` don't.
            .args(
                (request.body.is_some() && repository.forge == ForgeKind::GitLab)
                    .then_some("--header=Content-Type: application/json"),
            )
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
                Refused::Other(format!(
                    "{}'s command line tool ({}) doesn't start on this device.",
                    repository.forge.title(),
                    repository.forge.cli()
                ))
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
            return Err(Refused::Other(format!(
                "{} didn't answer in time.",
                repository.forge.title()
            )));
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

/// What `gh` or `glab` said, in Aitvaras's words: its own may hold anything.
fn why(forge: ForgeKind, code: Option<i32>, said: &str) -> Refused {
    let (title, cli) = (forge.title(), forge.cli());
    let text = said.to_ascii_lowercase();
    let says = |parts: &[&str]| parts.iter().any(|part| text.contains(part));
    let signed_out = says(&[
        "gh auth login",
        "http 401",
        "bad credentials",
        "glab auth login",
    ]);
    let words = if code == Some(4) || signed_out {
        return Refused::Other(format!(
            "The user isn't signed in to {title} on this device. They can sign in with \
             `{cli} auth login`."
        ));
    } else if says(&["rate limit", "http 429"]) {
        "allows no more requests for now. Try again later."
    } else if says(&["http 404", "http 410", "http 451"]) {
        return Refused::NotFound;
    } else if says(&["http 406"]) {
        "can't show this, it is too long. Fetch the branch and read it with git."
    } else if says(&["http 403"]) && says(&["upgrade to github"]) {
        return Refused::NotInPlan;
    } else if says(&["http 403", "saml", "sso"]) {
        "doesn't let the user's login do this."
    } else if says(&["http 422", "http 400", "glab: map["]) {
        "refuses it as it is, such as a comment on a line the changes don't show."
    } else if says(&["http 5"]) {
        "has a problem of its own. Try again later."
    } else if says(&[
        "error connecting",
        "dial tcp",
        "no such host",
        "timeout",
        "unreachable",
    ]) {
        "can't be reached from this device."
    } else {
        return Refused::Other(format!(
            "{title}'s command line tool ({cli}) gave no answer."
        ));
    };
    Refused::Other(format!("{title} {words}"))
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

    #[test]
    fn a_repository_on_gitlab_is_one_with_its_groups() {
        let host = "gitlab.com";
        for (text, is) in [
            ("https://gitlab.com/alex/site.git", "gitlab.com/alex/site"),
            ("gitlab.com/Team/Apps/site", "gitlab.com/team/apps/site"),
            (
                &format!("git@{host}:team/apps/site.git"),
                "gitlab.com/team/apps/site",
            ),
            (
                &format!("ssh://git@altssh.{host}:443/alex/site.git"),
                "gitlab.com/alex/site",
            ),
            (
                "https://gitlab.example.org/team/x.y",
                "gitlab.example.org/team/x.y",
            ),
            (
                "ssh://git@gitlab.example.org:2222/team/site",
                "gitlab.example.org/team/site",
            ),
        ] {
            let found = Repository::parse(text).unwrap();
            assert_eq!(found.to_string(), is, "{text}");
            assert_eq!(found.forge(), ForgeKind::GitLab);
            // What an agent reads leads to the same one again.
            assert_eq!(Repository::parse(is), Some(found));
        }
        let nested = Repository::parse("gitlab.com/team/apps/site").unwrap();
        assert_eq!(
            nested.path("merge_requests/7"),
            "projects/team%2Fapps%2Fsite/merge_requests/7"
        );
        for bad in [
            "gitlab.com/site",
            "gitlab.com/alex/site/-/issues",
            "gitlab.com/alex/../site",
            "gitlab.com/alex//site",
            "gitlab.com/alex/si%2Fte",
            "gitlab.com/alex/site?x=1",
            "gitlab.com/:id/site",
            "https://gitlab.example.org:8443/alex/site",
            "https://gitlab.com-work.evil.example-1/alex/site",
            "ssh://git@work.gitlab.com/alex/site",
            "ssh://git@gitlab-work/alex/site",
            "git.example.org/alex/site",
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
            let words = why(ForgeKind::GitHub, code, &format!("{said} {secret}"));
            let words = words.words(ForgeKind::GitHub);
            assert!(!words.contains(&secret), "{words}");
            assert_eq!(
                words.contains("gh auth login"),
                said.contains("401") || code == Some(4)
            );
        }
        let why = |said: &str| why(ForgeKind::GitHub, Some(1), said);
        assert_eq!(why("gh: Not Found (HTTP 404)"), Refused::NotFound);
        let plan = "gh: Upgrade to GitHub Pro or make this repository public to enable this \
                    feature. (HTTP 403)";
        assert_eq!(why(plan), Refused::NotInPlan);
    }

    #[tokio::test]
    async fn of_a_long_answer_the_end_stays() {
        let long: Vec<u8> = (0..300_000u32).map(|n| (n % 251) as u8).collect();
        let kept = tail(Some(&long[..]), 1000).await;
        assert_eq!(kept, long[long.len() - 1000..]);
        assert_eq!(tail(Some(&b"short"[..]), 1000).await, b"short");
    }
}

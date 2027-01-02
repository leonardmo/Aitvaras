//! Signing a CLI in from another device (D13, #146).
//!
//! The CLI runs its own login on this peer; Aitvaras only reads what it
//! shows (a link, a device code) and what it asks a browser to open, and
//! hands those to the device the user is at. What each CLI does, from the
//! spike in `docs/features/agents.md` ("Signing in from another device"):
//!
//! - **Claude Code** (`claude auth login`) opens `BROWSER` with a link whose
//!   `redirect_uri` is `http://localhost:<port>/callback`, and listens on
//!   that port. The device relays the browser's callback over the mesh
//!   ([`relay_callback`]). It also prints a second link whose page shows a
//!   code to paste, the fallback ([`LoginSession::paste`]).
//! - **Codex** (`codex login --device-auth`) prints a device link and a
//!   one-time code; the login finishes in the browser.
//! - **GitHub CLI** (`gh auth login --web`) the same, with its device code.
//! - **GitLab CLI** (`glab auth login --device`) the same.
//!
//! The one-time code, the callback and pasted codes are never stored or
//! logged; the CLI keeps its tokens in its own store.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, mpsc, oneshot};

use aitvaras_sandbox::disclaim::{Environment, disclaim};
use aitvaras_sandbox::spawn::default_signals;

use crate::AgentKind;
use crate::launch;

/// The CLIs Aitvaras can sign in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LoginCli {
    ClaudeCode,
    Codex,
    GitHub,
    GitLab,
}

impl LoginCli {
    pub const ALL: [LoginCli; 4] = [
        LoginCli::ClaudeCode,
        LoginCli::Codex,
        LoginCli::GitHub,
        LoginCli::GitLab,
    ];

    pub fn title(self) -> &'static str {
        match self {
            LoginCli::ClaudeCode => "Claude Code",
            LoginCli::Codex => "Codex",
            LoginCli::GitHub => "GitHub CLI",
            LoginCli::GitLab => "GitLab CLI",
        }
    }

    pub fn program(self) -> &'static str {
        match self {
            LoginCli::ClaudeCode => "claude",
            LoginCli::Codex => "codex",
            LoginCli::GitHub => "gh",
            LoginCli::GitLab => "glab",
        }
    }

    /// Its maker's own install command; `None` where that differs per
    /// system ([`Self::install_docs`] has one for each).
    pub fn install_command(self) -> Option<&'static str> {
        match self {
            LoginCli::ClaudeCode => Some("curl -fsSL https://claude.ai/install.sh | bash"),
            LoginCli::Codex => Some("npm install -g @openai/codex"),
            LoginCli::GitHub | LoginCli::GitLab => None,
        }
    }

    /// Where its maker's install instructions are.
    pub fn install_docs(self) -> &'static str {
        match self {
            LoginCli::ClaudeCode => "https://code.claude.com/docs/en/setup",
            LoginCli::Codex => "https://github.com/openai/codex",
            LoginCli::GitHub => "https://github.com/cli/cli#installation",
            LoginCli::GitLab => "https://gitlab.com/gitlab-org/cli#installation",
        }
    }

    pub fn agent(self) -> Option<AgentKind> {
        match self {
            LoginCli::ClaudeCode => Some(AgentKind::Claude),
            LoginCli::Codex => Some(AgentKind::Codex),
            LoginCli::GitHub | LoginCli::GitLab => None,
        }
    }

    /// The login command's arguments: the CLI's own login, in the variant
    /// that works without a browser on this machine.
    pub fn login_args(self) -> &'static [&'static str] {
        match self {
            LoginCli::ClaudeCode => &["auth", "login"],
            LoginCli::Codex => &["login", "--device-auth"],
            LoginCli::GitHub => &[
                "auth",
                "login",
                "--web",
                "--hostname",
                "github.com",
                "--git-protocol",
                "https",
                "--skip-ssh-key",
            ],
            LoginCli::GitLab => &[
                "auth",
                "login",
                "--device",
                "--hostname",
                "gitlab.com",
                "--git-protocol",
                "https",
                "--setup-git-credential-helper",
            ],
        }
    }

    /// The command that says whether it's signed in. Its output is
    /// classified like the agent setup check (`probe`), so an API key
    /// shows as one; `gh` and `glab` answer by exit code.
    pub fn status_args(self) -> &'static [&'static str] {
        match self {
            LoginCli::ClaudeCode => &["auth", "status", "--json"],
            LoginCli::Codex => &["login", "status"],
            LoginCli::GitHub => &["auth", "status", "--hostname", "github.com"],
            LoginCli::GitLab => &["auth", "status", "--hostname", "gitlab.com"],
        }
    }

    /// The command that signs it out, removing its stored login; `None`
    /// for a CLI Aitvaras doesn't sign out.
    pub fn logout_args(self) -> Option<&'static [&'static str]> {
        match self {
            LoginCli::ClaudeCode => Some(&["auth", "logout"]),
            LoginCli::Codex => Some(&["logout"]),
            LoginCli::GitHub | LoginCli::GitLab => None,
        }
    }

    /// Whether the user finishes by entering a code shown on this device
    /// (a device-code login) rather than by a callback.
    pub fn uses_device_code(self) -> bool {
        matches!(self, LoginCli::Codex | LoginCli::GitHub | LoginCli::GitLab)
    }
}

/// Where a login's browser callback goes: the CLI's port on this peer's
/// loopback, the path and the `state` it expects. Taken only from the link
/// the CLI asked a browser to open, never from the relaying device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Callback {
    pub port: u16,
    pub path: String,
    pub state: String,
}

/// What the login shows the user so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoginPrompt {
    /// The link to open: the provider's sign-in page.
    pub link: Option<String>,
    /// For Claude Code: a second link whose page shows a code to paste,
    /// when the callback can't be relayed.
    pub fallback_link: Option<String>,
    /// The one-time code to enter on the provider's page (device logins).
    pub device_code: Option<String>,
    /// Set when the link calls back to the CLI on `localhost`.
    pub callback: Option<Callback>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginEvent {
    /// The prompt changed (a link or a code appeared).
    Prompt(LoginPrompt),
    /// The CLI ended: signed in when `success`.
    Exited { success: bool },
}

/// A running CLI login. Dropping it ends the CLI.
#[derive(Debug)]
pub struct LoginSession {
    events: mpsc::Receiver<LoginEvent>,
    stdin: Mutex<Option<ChildStdin>>,
    stop: Option<oneshot::Sender<()>>,
}

impl LoginSession {
    /// The next event; `None` after `Exited`.
    pub async fn next(&mut self) -> Option<LoginEvent> {
        self.events.recv().await
    }

    /// Types a code into the CLI ("Paste code here"). The code is not kept.
    pub async fn paste(&self, code: &str) -> Result<(), String> {
        let code = code.trim();
        if code.is_empty() || code.len() > 4096 || code.chars().any(char::is_control) {
            return Err("That doesn't look like a sign-in code.".into());
        }
        let mut stdin = self.stdin.lock().await;
        let Some(pipe) = stdin.as_mut() else {
            return Err("The sign-in already ended.".into());
        };
        let mut line = code.as_bytes().to_vec();
        line.push(b'\n');
        pipe.write_all(&line)
            .await
            .map_err(|_| "The sign-in already ended.".to_owned())?;
        pipe.flush()
            .await
            .map_err(|_| "The sign-in already ended.".to_owned())
    }

    /// Ends the CLI.
    pub fn cancel(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Drop for LoginSession {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// How to run a CLI's login on this peer.
#[derive(Clone, Debug)]
pub struct LoginCommand {
    pub cli: LoginCli,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// The child's environment, without `BROWSER` (added by [`start`]).
    pub env: Vec<(String, String)>,
    /// A private folder for this login's browser hand-off; created 0700.
    pub scratch: PathBuf,
}

/// The child environment for a login: what agent CLIs inherit
/// ([`launch::child_env`]), with `PATH` from the parent. Creates
/// Aitvaras's Codex home first: Codex refuses to start, even to sign in
/// or report its status, when `CODEX_HOME` names a missing folder.
pub fn login_env(parent: &[(String, String)]) -> Vec<(String, String)> {
    if let Some((_, home)) = parent.iter().find(|(key, _)| key == "HOME") {
        // A failure shows as Codex's own error when it starts.
        let _ = launch::ensure_codex_home(Path::new(home));
    }
    let spec = launch::LaunchSpec::new("/", launch::Profile::default_home("default"));
    // The Claude variables child_env adds are harmless for a login, but
    // only the inherited basics are needed.
    let mut env = launch::child_env(AgentKind::Codex, parent, &spec);
    // Each CLI signs in to the folder Aitvaras launches it with, not the
    // user's own (`launch::CLAUDE_HOME`, `launch::CODEX_HOME_DIR`, the
    // latter from `child_env`); the other CLIs ignore it.
    env.extend(launch::claude_config_env(parent));
    // Claude Code never updates itself when Aitvaras runs it (D37), also
    // to sign in, to say its status or to sign out.
    env.retain(|(key, _)| !launch::NO_UPDATES.contains(&key.as_str()));
    env.extend(launch::NO_UPDATES.map(|key| (key.to_owned(), "1".to_owned())));
    env.push(("NO_COLOR".to_owned(), "1".to_owned()));
    // `gh` and `glab` sign in where the tools look for it (D38).
    let moved = ["GH_CONFIG_DIR", "GLAB_CONFIG_DIR", "XDG_CONFIG_HOME"];
    env.retain(|(key, _)| !moved.contains(&key.as_str()));
    let moved = parent
        .iter()
        .filter(|(key, _)| moved.contains(&key.as_str()));
    env.extend(moved.cloned());
    env
}

/// [`login_env`] for an account with a CLI home of its own (#344): the
/// CLI signs in, reports and signs out there and nowhere else. Makes the
/// folder if it's missing.
pub fn account_env(
    parent: &[(String, String)],
    kind: AgentKind,
    home: &Path,
) -> std::io::Result<Vec<(String, String)>> {
    launch::ensure_account_home(home)?;
    let key = match kind {
        AgentKind::Claude => "CLAUDE_CONFIG_DIR",
        AgentKind::Codex => "CODEX_HOME",
        AgentKind::Pi => return Err(std::io::Error::other("Pi has no accounts")),
    };
    let mut env = login_env(parent);
    env.retain(|(name, _)| name != key);
    env.push((key.to_owned(), home.to_string_lossy().into_owned()));
    Ok(env)
}

/// Where the program is, through the same search as agent launches; `gh`
/// in `PATH` and the usual folders.
pub fn locate(cli: LoginCli, path_var: Option<&str>, home: Option<&Path>) -> Option<PathBuf> {
    let executable = |path: &Path| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    };
    if let Some(kind) = cli.agent() {
        return launch::locate(kind, path_var, home, &executable);
    }
    let mut dirs: Vec<PathBuf> = path_var
        .unwrap_or_default()
        .split(':')
        .filter(|dir| dir.starts_with('/'))
        .map(PathBuf::from)
        .collect();
    if let Some(home) = home {
        dirs.push(home.join(".local/bin"));
    }
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    dirs.into_iter()
        .map(|dir| dir.join(cli.program()))
        .find(|candidate| executable(candidate))
}

/// The helper `BROWSER` points at: it writes the link next to itself
/// instead of opening a browser on this machine.
const BROWSER_HELPER: &str = "#!/bin/sh\n\
# Aitvaras: hands the sign-in link to the device the user is at.\n\
printf '%s\\n' \"$1\" > \"$0.url.tmp\" && mv \"$0.url.tmp\" \"$0.url\"\n";

/// How often the browser hand-off file is checked.
const HANDOFF_POLL: Duration = Duration::from_millis(100);
/// Most output read from a CLI login, per stream.
const MAX_OUTPUT_LINES: usize = 400;

/// Starts the CLI's login.
pub fn start(command: &LoginCommand) -> std::io::Result<LoginSession> {
    if let Some(kind) = command.cli.agent() {
        crate::cli_home::clean_for(kind, &command.env)?;
    }
    std::fs::create_dir_all(&command.scratch)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&command.scratch, std::fs::Permissions::from_mode(0o700))?;
    }
    let helper = command.scratch.join("open-link");
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o700);
        }
        use std::io::Write;
        options
            .open(&helper)?
            .write_all(BROWSER_HELPER.as_bytes())?;
    }
    let handoff = command.scratch.join("open-link.url");
    let _ = std::fs::remove_file(&handoff);

    let mut child = Command::new(&command.program);
    default_signals(child.as_std_mut());
    child
        .args(&command.args)
        .env_clear()
        .envs(command.env.iter().map(|(k, v)| (k, v)))
        .env("BROWSER", &helper)
        .env("GH_BROWSER", &helper)
        .current_dir(&command.scratch)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    disclaim(child.as_std_mut(), Environment::Cleared)?;
    let mut child = child.spawn()?;
    let stdin = child.stdin.take();
    let (events, rx) = mpsc::channel(16);
    let (stop, stopped) = oneshot::channel();
    tokio::spawn(watch(
        command.cli,
        child,
        handoff,
        command.scratch.clone(),
        events,
        stopped,
    ));
    Ok(LoginSession {
        events: rx,
        stdin: Mutex::new(stdin),
        stop: Some(stop),
    })
}

async fn watch(
    cli: LoginCli,
    mut child: Child,
    handoff: PathBuf,
    scratch: PathBuf,
    events: mpsc::Sender<LoginEvent>,
    mut stopped: oneshot::Receiver<()>,
) {
    let mut out = child.stdout.take().map(|s| BufReader::new(s).lines());
    let mut err = child.stderr.take().map(|s| BufReader::new(s).lines());
    let mut prompt = LoginPrompt::default();
    let mut lines = 0usize;
    let mut poll = tokio::time::interval(HANDOFF_POLL);
    let success = loop {
        let mut changed = false;
        tokio::select! {
            line = next_line(&mut out) => match line {
                Some(line) if lines < MAX_OUTPUT_LINES => {
                    lines += 1;
                    changed = read_line(cli, &line, &mut prompt);
                }
                Some(_) => {}
                None => out = None,
            },
            line = next_line(&mut err) => match line {
                Some(line) if lines < MAX_OUTPUT_LINES => {
                    lines += 1;
                    changed = read_line(cli, &line, &mut prompt);
                }
                Some(_) => {}
                None => err = None,
            },
            _ = poll.tick() => {
                if let Ok(link) = tokio::fs::read_to_string(&handoff).await {
                    let _ = tokio::fs::remove_file(&handoff).await;
                    changed = read_browser_link(link.trim(), &mut prompt);
                }
            }
            status = child.wait() => break status.map(|s| s.success()).unwrap_or(false),
            _ = &mut stopped => {
                let _ = child.kill().await;
                break false;
            }
        }
        if changed
            && events
                .send(LoginEvent::Prompt(prompt.clone()))
                .await
                .is_err()
        {
            let _ = child.kill().await;
            break false;
        }
    };
    let _ = tokio::fs::remove_dir_all(&scratch).await;
    let _ = events.send(LoginEvent::Exited { success }).await;
}

async fn next_line<R: tokio::io::AsyncBufRead + Unpin>(
    lines: &mut Option<tokio::io::Lines<R>>,
) -> Option<String> {
    match lines {
        Some(l) => l.next_line().await.ok().flatten(),
        None => std::future::pending().await,
    }
}

/// Reads one line of the CLI's output into the prompt. True when it
/// changed.
pub fn read_line(cli: LoginCli, line: &str, prompt: &mut LoginPrompt) -> bool {
    let line = strip_ansi(line);
    let before = prompt.clone();
    for token in line.split_whitespace() {
        let token = token.trim_matches(|c: char| matches!(c, '(' | ')' | '<' | '>' | ',' | '.'));
        if let Some(link) = https_link(token) {
            match cli {
                // The printed link is the paste-a-code variant; the one
                // handed to the browser is the callback one.
                LoginCli::ClaudeCode => {
                    if prompt.fallback_link.is_none() {
                        prompt.fallback_link = Some(link);
                    }
                }
                LoginCli::Codex | LoginCli::GitHub | LoginCli::GitLab => {
                    if prompt.link.is_none() {
                        prompt.link = Some(link);
                    }
                }
            }
        } else if cli.uses_device_code()
            && prompt.device_code.is_none()
            && (is_device_code(token) || (cli == LoginCli::GitLab && is_gitlab_code(&line, token)))
        {
            prompt.device_code = Some(token.to_owned());
        }
    }
    *prompt != before
}

/// Reads the link the CLI asked a browser to open. True when it changed.
pub fn read_browser_link(link: &str, prompt: &mut LoginPrompt) -> bool {
    let Some(link) = https_link(link) else {
        return false;
    };
    let before = prompt.clone();
    prompt.callback = callback_of(&link);
    prompt.link = Some(link);
    *prompt != before
}

/// Only `https` links, with a host, of a sane length.
fn https_link(text: &str) -> Option<String> {
    if text.len() > 8192 {
        return None;
    }
    let url = url::Url::parse(text).ok()?;
    (url.scheme() == "https" && url.host_str().is_some_and(|h| !h.is_empty()))
        .then(|| url.to_string())
}

/// The loopback callback a link names in `redirect_uri`, with its `state`.
pub fn callback_of(link: &str) -> Option<Callback> {
    let url = url::Url::parse(link).ok()?;
    let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    let get = |key: &str| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    let redirect = url::Url::parse(&get("redirect_uri")?).ok()?;
    let state = get("state")?;
    let loopback = matches!(redirect.host_str(), Some("localhost" | "127.0.0.1"));
    if redirect.scheme() != "http" || !loopback || state.is_empty() {
        return None;
    }
    Some(Callback {
        port: redirect.port()?,
        path: redirect.path().to_owned(),
        state,
    })
}

/// `ABCD-1234` style codes (4 characters, a dash, 4 to 6 characters).
fn is_device_code(token: &str) -> bool {
    let Some((a, b)) = token.split_once('-') else {
        return false;
    };
    let part = |s: &str, min: usize, max: usize| {
        (min..=max).contains(&s.len())
            && s.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    };
    part(a, 4, 4) && part(b, 4, 6) && token.chars().any(|c| c.is_ascii_digit())
}

/// GitLab's codes have no dash, so only where `glab` says that it is one.
fn is_gitlab_code(line: &str, token: &str) -> bool {
    line.trim_end()
        .strip_suffix(token)
        .is_some_and(|before| before.trim_end().ends_with("code:"))
        && (6..=12).contains(&token.len())
        && token
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// What a relayed callback got back from the CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelayReply {
    pub status: u16,
}

/// How long the CLI may take to answer its callback.
const RELAY_TIMEOUT: Duration = Duration::from_secs(20);

/// Hands a browser's callback to the CLI listening on this peer's
/// loopback: `GET <path>?<query>` to `127.0.0.1:<port>`. The caller checks
/// the target against the login's [`Callback`] first.
pub async fn relay_callback(port: u16, target: &str) -> Result<RelayReply, String> {
    if !target.starts_with('/') || target.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("not a callback".into());
    }
    let call = async {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .map_err(|_| "the sign-in isn't waiting any more".to_owned())?;
        let request =
            format!("GET {target} HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n");
        stream
            .write_all(request.as_bytes())
            .await
            .map_err(|_| "the sign-in isn't waiting any more".to_owned())?;
        let mut head = Vec::with_capacity(256);
        let mut limited = stream.take(16 * 1024);
        let mut buf = [0u8; 1024];
        loop {
            let n = limited
                .read(&mut buf)
                .await
                .map_err(|_| "the CLI didn't answer".to_owned())?;
            if n == 0 {
                break;
            }
            head.extend_from_slice(&buf[..n]);
            if head.windows(2).any(|w| w == b"\r\n") {
                break;
            }
        }
        let line = String::from_utf8_lossy(&head);
        let status = line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(|| "the CLI didn't answer".to_owned())?;
        Ok(RelayReply { status })
    };
    tokio::time::timeout(RELAY_TIMEOUT, call)
        .await
        .map_err(|_| "the CLI didn't answer".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_device_login_output_gives_link_and_code() {
        let mut p = LoginPrompt::default();
        for line in [
            "Follow these steps to sign in with ChatGPT using device code authorization:",
            "1. Open this link in your browser and sign in to your account",
            "   \u{1b}[94mhttps://auth.example.com/codex/device\u{1b}[0m",
            "2. Enter this one-time code \u{1b}[90m(expires in 15 minutes)\u{1b}[0m",
            "   \u{1b}[94mABCD-12EFG\u{1b}[0m",
        ] {
            read_line(LoginCli::Codex, line, &mut p);
        }
        assert_eq!(
            p.link.as_deref(),
            Some("https://auth.example.com/codex/device")
        );
        assert_eq!(p.device_code.as_deref(), Some("ABCD-12EFG"));
        assert_eq!(p.callback, None);
    }

    #[test]
    fn gh_device_login_output_gives_link_and_code() {
        let mut p = LoginPrompt::default();
        read_line(
            LoginCli::GitHub,
            "! One-time code (9BAC-4201) copied to clipboard",
            &mut p,
        );
        read_line(
            LoginCli::GitHub,
            "Open this URL to continue in your web browser: https://github.example/login/device",
            &mut p,
        );
        assert_eq!(p.device_code.as_deref(), Some("9BAC-4201"));
        assert_eq!(
            p.link.as_deref(),
            Some("https://github.example/login/device")
        );
    }

    #[test]
    fn claude_printed_link_is_the_fallback_and_the_browser_link_calls_back() {
        let mut p = LoginPrompt::default();
        read_line(
            LoginCli::ClaudeCode,
            "https://claude.example/oauth/authorize?abc",
            &mut p,
        );
        assert_eq!(
            p.fallback_link.as_deref(),
            Some("https://claude.example/oauth/authorize?abc")
        );
        assert_eq!(p.device_code, None, "no device code for Claude Code");
        let link = "https://claude.example/oauth/authorize?code=true&redirect_uri=http%3A%2F%2Flocalhost%3A56133%2Fcallback&state=s3cr3t";
        assert!(read_browser_link(link, &mut p));
        assert_eq!(
            p.callback,
            Some(Callback {
                port: 56133,
                path: "/callback".into(),
                state: "s3cr3t".into()
            })
        );
    }

    #[test]
    fn only_https_links_and_only_loopback_http_callbacks_count() {
        let mut p = LoginPrompt::default();
        assert!(!read_browser_link("http://plain.example/login", &mut p));
        assert!(!read_browser_link("javascript:alert(1)", &mut p));
        assert!(!read_browser_link("file:///etc/passwd", &mut p));
        assert_eq!(p, LoginPrompt::default());
        for redirect in [
            "https%3A%2F%2Flocalhost%3A1%2Fcb",
            "http%3A%2F%2Fattacker.example%3A1%2Fcb",
            "http%3A%2F%2F192.0.2.1%3A1%2Fcb",
            "http%3A%2F%2Flocalhost%2Fcb",
        ] {
            let link = format!("https://p.example/a?redirect_uri={redirect}&state=x");
            assert_eq!(callback_of(&link), None, "{redirect}");
        }
        assert_eq!(
            callback_of("https://p.example/a?redirect_uri=http%3A%2F%2F127.0.0.1%3A9%2Fcb"),
            None,
            "no state"
        );
    }

    #[test]
    fn device_codes_need_the_shape_and_a_digit() {
        assert!(is_device_code("ABCD-1234"));
        assert!(is_device_code("MNMZ-Y4R2O"));
        assert!(!is_device_code("SIGN-INTO"));
        assert!(!is_device_code("abcd-1234"));
        assert!(!is_device_code("ABC-1234"));
        assert!(!is_device_code("ABCD-1234567"));
    }

    #[test]
    fn a_gitlab_code_and_link_are_read() {
        let mut prompt = LoginPrompt::default();
        for line in [
            "First copy your one-time code: 12AB34CD",
            "Then open this URL on any device to authorize: https://gitlab.com/oauth/device",
            "Waiting for authorization...",
        ] {
            read_line(LoginCli::GitLab, line, &mut prompt);
        }
        assert_eq!(prompt.device_code.as_deref(), Some("12AB34CD"));
        assert_eq!(
            prompt.link.as_deref(),
            Some("https://gitlab.com/oauth/device")
        );
        assert!(!is_gitlab_code("Waiting for WORDS", "WORDS"));
    }
}

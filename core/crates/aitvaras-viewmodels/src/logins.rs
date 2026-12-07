//! Signing CLIs in from another device (D13, #146; agents.md, "Signing in
//! from another device").
//!
//! A login starts only through the `agent.login` tool, which is
//! `confirmable`: asking for one makes an approval card on this peer, and
//! the CLI's own login runs after a paired device approves it. Its link and
//! device code then show on the Devices screen of the device that asked.
//! A browser callback to the CLI's `localhost` port is relayed by that
//! device, once, within the window, and only with the `state` the CLI put
//! in its link. Codes and callbacks are never stored or logged.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aitvaras_agents::login::{self, Callback, LoginCli, LoginCommand, LoginEvent, LoginPrompt};
use aitvaras_agents::probe::{self, SetupState};
use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use crate::error::CoreError;

/// The policy tool that starts a CLI login.
pub const LOGIN_TOOL: &str = "agent.login";
/// How long a login may take from the request to the callback.
pub const LOGIN_WINDOW: Duration = Duration::from_secs(10 * 60);
/// Ended logins stay on the screen this long.
const KEEP_ENDED: Duration = Duration::from_secs(5 * 60);
/// Logins in progress at once on one peer.
const MAX_OPEN: usize = 8;

/// The CLIs a peer can sign in, as apps see them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum SignInCli {
    ClaudeCode,
    Codex,
    GitHub,
}

impl SignInCli {
    pub const ALL: [SignInCli; 3] = [SignInCli::ClaudeCode, SignInCli::Codex, SignInCli::GitHub];

    pub(crate) fn login(self) -> LoginCli {
        match self {
            SignInCli::ClaudeCode => LoginCli::ClaudeCode,
            SignInCli::Codex => LoginCli::Codex,
            SignInCli::GitHub => LoginCli::GitHub,
        }
    }
}

/// Whether a CLI on the peer is ready.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum SignInState {
    /// Not installed.
    Missing,
    SignedOut,
    SignedIn,
    /// Signed in with an API key instead of a subscription login. Aitvaras
    /// uses API keys only when the user added one (D13).
    ApiKey,
    /// Not checked yet, or the check didn't answer.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct CliRow {
    pub cli: SignInCli,
    pub title: String,
    pub state: SignInState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum LoginStage {
    /// The approval card waits.
    Approval,
    /// The CLI is starting.
    Starting,
    /// The link (and code) are ready; the user signs in in the browser.
    Waiting,
    SignedIn,
    Failed,
    Expired,
    Cancelled,
}

impl LoginStage {
    fn ended(self) -> bool {
        matches!(
            self,
            LoginStage::SignedIn | LoginStage::Failed | LoginStage::Expired | LoginStage::Cancelled
        )
    }
}

/// One login, as the Devices screen shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct LoginRow {
    pub id: String,
    pub cli: SignInCli,
    pub title: String,
    pub stage: LoginStage,
    /// The provider's sign-in page.
    pub link: Option<String>,
    /// The link's host, shown large so the user can check it.
    pub link_host: Option<String>,
    /// Claude Code: a page that shows a code to paste instead.
    pub fallback_link: Option<String>,
    /// The one-time code to enter on the provider's page.
    pub device_code: Option<String>,
    /// The link calls back to the CLI: the device must relay it.
    pub relays_callback: bool,
    /// The CLI reads a pasted code.
    pub accepts_code: bool,
    /// The callback port on `localhost`, when it relays one.
    pub callback_port: Option<u16>,
    /// Why it failed, in words for the user.
    pub message: Option<String>,
    /// When the window closes (Unix ms).
    pub expires_ms: u64,
}

/// How a peer runs and checks CLI logins.
#[async_trait]
pub trait LoginRunner: Send + Sync + std::fmt::Debug {
    /// The login command, or `None` when the CLI isn't installed.
    fn command(&self, cli: LoginCli, scratch: PathBuf) -> Option<LoginCommand>;
    /// Whether the CLI is installed and signed in.
    async fn check(&self, cli: LoginCli) -> SignInState;
}

/// The CLIs installed on this machine.
#[derive(Clone, Debug)]
pub struct InstalledLogins {
    parent_env: Vec<(String, String)>,
    home: Option<PathBuf>,
}

impl InstalledLogins {
    pub fn from_environment() -> Self {
        InstalledLogins {
            parent_env: std::env::vars().collect(),
            home: std::env::var_os("HOME").map(PathBuf::from),
        }
    }

    /// The CLIs found with this environment (its `PATH`) and home.
    pub fn with_env(parent_env: Vec<(String, String)>, home: Option<PathBuf>) -> Self {
        InstalledLogins { parent_env, home }
    }

    fn program(&self, cli: LoginCli) -> Option<PathBuf> {
        let path = self
            .parent_env
            .iter()
            .find(|(k, _)| k == "PATH")
            .map(|(_, v)| v.as_str());
        login::locate(cli, path, self.home.as_deref())
    }
}

#[async_trait]
impl LoginRunner for InstalledLogins {
    fn command(&self, cli: LoginCli, scratch: PathBuf) -> Option<LoginCommand> {
        Some(LoginCommand {
            cli,
            program: self.program(cli)?,
            args: cli.login_args().iter().map(|s| (*s).to_owned()).collect(),
            env: login::login_env(&self.parent_env),
            scratch,
        })
    }

    async fn check(&self, cli: LoginCli) -> SignInState {
        let Some(program) = self.program(cli) else {
            return SignInState::Missing;
        };
        let output = tokio::process::Command::new(program)
            .args(cli.status_args())
            .env_clear()
            .envs(login::login_env(&self.parent_env))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .output();
        let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(15), output).await else {
            return SignInState::Unknown;
        };
        // The same classifiers as the agent setup check, so an API key is
        // never shown as a subscription login (D13).
        // Claude's JSON is on stdout; `codex login status` answers on
        // stderr, so Codex reads both streams.
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let both = format!("{stdout}{}", String::from_utf8_lossy(&output.stderr));
        let ok = output.status.success();
        let setup = match cli {
            LoginCli::ClaudeCode => probe::claude_login(&stdout, String::new()),
            LoginCli::Codex => probe::codex_login(ok, &both, String::new()),
            LoginCli::GitHub => {
                return if ok {
                    SignInState::SignedIn
                } else {
                    SignInState::SignedOut
                };
            }
        };
        match setup {
            SetupState::Ready { .. } => SignInState::SignedIn,
            SetupState::ApiKey { .. } => SignInState::ApiKey,
            SetupState::SignedOut { .. } => SignInState::SignedOut,
            SetupState::Missing => SignInState::Missing,
            _ => SignInState::Unknown,
        }
    }
}

enum Control {
    Paste(String, oneshot::Sender<Result<(), String>>),
    Cancel,
}

struct Entry {
    row: LoginRow,
    cli: LoginCli,
    /// The device that asked; only it may relay or paste.
    owner: String,
    deadline: Instant,
    callback: Option<Callback>,
    /// A callback was relayed: a second one is refused.
    used: bool,
    control: Option<mpsc::Sender<Control>>,
    ended_at: Option<Instant>,
}

struct Inner {
    entries: HashMap<String, Entry>,
    order: Vec<String>,
    clis: Vec<CliRow>,
    checked: Option<Instant>,
}

/// Every CLI login on this peer.
pub struct Logins {
    inner: Mutex<Inner>,
    changed: watch::Sender<u64>,
    runner: Arc<dyn LoginRunner>,
    scratch: PathBuf,
    window: Duration,
}

impl std::fmt::Debug for Logins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Logins").finish_non_exhaustive()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn invalid(message: &str) -> CoreError {
    CoreError::Invalid {
        message: message.to_owned(),
    }
}

impl Logins {
    /// `scratch` holds each login's private browser hand-off folder.
    pub fn new(runner: Arc<dyn LoginRunner>, scratch: PathBuf, window: Duration) -> Arc<Self> {
        let clis = SignInCli::ALL
            .iter()
            .map(|cli| CliRow {
                cli: *cli,
                title: cli.login().title().to_owned(),
                state: SignInState::Unknown,
            })
            .collect();
        Arc::new(Logins {
            inner: Mutex::new(Inner {
                entries: HashMap::new(),
                order: Vec::new(),
                clis,
                checked: None,
            }),
            changed: watch::channel(0).0,
            runner,
            scratch,
            window,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn bump(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    /// Fires on every change of [`Logins::rows`] or [`Logins::clis`].
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// The sign-ins `owner` started: only the device that asked sees a
    /// login's link and code.
    pub fn rows_for(&self, owner: &str) -> Vec<LoginRow> {
        let mut inner = self.lock();
        let now = Instant::now();
        let stale: Vec<String> = inner
            .entries
            .iter()
            .filter(|(_, e)| {
                e.ended_at
                    .is_some_and(|t| now.duration_since(t) > KEEP_ENDED)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in &stale {
            inner.entries.remove(id);
        }
        inner.order.retain(|id| !stale.contains(id));
        inner
            .order
            .iter()
            .filter_map(|id| inner.entries.get(id))
            .filter(|e| e.owner == owner)
            .map(|e| e.row.clone())
            .collect()
    }

    pub fn clis(&self) -> Vec<CliRow> {
        self.lock().clis.clone()
    }

    /// Checks every CLI again, at most every half minute unless `force`.
    pub async fn refresh(self: &Arc<Self>, force: bool) {
        {
            let mut inner = self.lock();
            if !force
                && inner
                    .checked
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(30))
            {
                return;
            }
            inner.checked = Some(Instant::now());
        }
        let mut states = Vec::new();
        for cli in SignInCli::ALL {
            states.push((cli, self.runner.check(cli.login()).await));
        }
        let mut inner = self.lock();
        for (cli, state) in states {
            if let Some(row) = inner.clis.iter_mut().find(|r| r.cli == cli) {
                row.state = state;
            }
        }
        drop(inner);
        self.bump();
    }

    /// Records a request from `owner`; the login starts when its card is
    /// approved ([`LoginTool`]).
    pub fn request(&self, cli: SignInCli, owner: String, id: String) -> Result<(), CoreError> {
        let mut inner = self.lock();
        let open = inner
            .entries
            .values()
            .filter(|e| !e.row.stage.ended())
            .count();
        if open >= MAX_OPEN {
            return Err(invalid(
                "Too many sign-ins are open. Finish or cancel one first.",
            ));
        }
        let expires_ms = now_ms() + self.window.as_millis() as u64;
        inner.entries.insert(
            id.clone(),
            Entry {
                row: LoginRow {
                    id: id.clone(),
                    cli,
                    title: cli.login().title().to_owned(),
                    stage: LoginStage::Approval,
                    link: None,
                    link_host: None,
                    fallback_link: None,
                    device_code: None,
                    relays_callback: false,
                    accepts_code: false,
                    callback_port: None,
                    message: None,
                    expires_ms,
                },
                cli: cli.login(),
                owner,
                deadline: Instant::now() + self.window,
                callback: None,
                used: false,
                control: None,
                ended_at: None,
            },
        );
        inner.order.push(id);
        drop(inner);
        self.bump();
        Ok(())
    }

    fn end(&self, id: &str, stage: LoginStage, message: Option<String>) {
        let mut inner = self.lock();
        if let Some(entry) = inner.entries.get_mut(id)
            && !entry.row.stage.ended()
        {
            entry.row.stage = stage;
            entry.row.message = message;
            // The code and links are of no use any more; drop them.
            entry.row.device_code = None;
            entry.row.link = None;
            entry.row.fallback_link = None;
            entry.callback = None;
            entry.control = None;
            entry.ended_at = Some(Instant::now());
        }
        drop(inner);
        self.bump();
    }

    /// The card was denied or the request failed before the CLI started.
    pub fn declined(&self, id: &str, message: String) {
        self.end(id, LoginStage::Cancelled, Some(message));
    }

    /// Runs the CLI's login: called by [`LoginTool`] once approved.
    async fn begin(self: &Arc<Self>, id: &str) -> Result<String, String> {
        let (cli, deadline) = {
            let mut inner = self.lock();
            let entry = inner
                .entries
                .get_mut(id)
                .ok_or_else(|| "There's no such sign-in.".to_owned())?;
            if entry.row.stage != LoginStage::Approval {
                return Err("This sign-in already started or ended.".into());
            }
            if Instant::now() >= entry.deadline {
                drop(inner);
                self.end(id, LoginStage::Expired, None);
                return Err("This sign-in request expired.".into());
            }
            entry.row.stage = LoginStage::Starting;
            (entry.cli, entry.deadline)
        };
        self.bump();
        let scratch = self.scratch.join(format!("login-{id}"));
        let Some(command) = self.runner.command(cli, scratch) else {
            let message = format!("{} isn't installed on this device.", cli.title());
            self.end(id, LoginStage::Failed, Some(message.clone()));
            return Err(message);
        };
        let session = match login::start(&command) {
            Ok(session) => session,
            Err(_) => {
                let message = format!("{} didn't start its sign-in.", cli.title());
                self.end(id, LoginStage::Failed, Some(message.clone()));
                return Err(message);
            }
        };
        let (control, commands) = mpsc::channel(4);
        if let Some(entry) = self.lock().entries.get_mut(id) {
            entry.control = Some(control);
        }
        tokio::spawn(
            self.clone()
                .drive(id.to_owned(), session, commands, deadline),
        );
        Ok(format!("Started signing in to {}", cli.title()))
    }

    async fn drive(
        self: Arc<Self>,
        id: String,
        mut session: login::LoginSession,
        mut commands: mpsc::Receiver<Control>,
        deadline: Instant,
    ) {
        let outcome = loop {
            tokio::select! {
                event = session.next() => match event {
                    Some(LoginEvent::Prompt(prompt)) => self.show(&id, &prompt),
                    Some(LoginEvent::Exited { success: true }) => break (LoginStage::SignedIn, None),
                    Some(LoginEvent::Exited { success: false }) | None => break (
                        LoginStage::Failed,
                        Some("The sign-in didn't finish. Try again.".to_owned()),
                    ),
                },
                command = commands.recv() => match command {
                    Some(Control::Paste(code, reply)) => {
                        let _ = reply.send(session.paste(&code).await);
                    }
                    Some(Control::Cancel) | None => {
                        session.cancel();
                        break (LoginStage::Cancelled, None);
                    }
                },
                () = tokio::time::sleep_until(deadline) => {
                    session.cancel();
                    break (LoginStage::Expired, Some("The sign-in took too long. Start it again.".to_owned()));
                }
            }
        };
        drop(session);
        self.end(&id, outcome.0, outcome.1);
        self.refresh(true).await;
    }

    fn show(&self, id: &str, prompt: &LoginPrompt) {
        let mut inner = self.lock();
        let Some(entry) = inner.entries.get_mut(id) else {
            return;
        };
        if entry.row.stage.ended() {
            return;
        }
        entry.row.stage = LoginStage::Waiting;
        entry.row.link_host = prompt
            .link
            .as_deref()
            .and_then(|l| url::Url::parse(l).ok())
            .and_then(|u| u.host_str().map(str::to_owned));
        entry.row.link = prompt.link.clone();
        entry.row.fallback_link = prompt.fallback_link.clone();
        entry.row.device_code = prompt.device_code.clone();
        entry.row.relays_callback = prompt.callback.is_some();
        entry.row.callback_port = prompt.callback.as_ref().map(|c| c.port);
        entry.row.accepts_code = prompt.fallback_link.is_some();
        entry.callback = prompt.callback.clone();
        drop(inner);
        self.bump();
    }

    /// Relays a browser callback from `from` to the CLI. `target` is the
    /// path and query the browser asked for.
    pub async fn callback(&self, id: &str, from: &str, target: &str) -> Result<(), CoreError> {
        let port = {
            let mut inner = self.lock();
            let entry = inner
                .entries
                .get_mut(id)
                .ok_or_else(|| invalid("This sign-in has ended."))?;
            if entry.owner != from {
                return Err(invalid("This sign-in was started on another device."));
            }
            if entry.row.stage.ended() || Instant::now() >= entry.deadline {
                return Err(invalid("This sign-in has ended."));
            }
            let callback = entry
                .callback
                .clone()
                .ok_or_else(|| invalid("This sign-in doesn't take a callback."))?;
            if entry.used {
                return Err(invalid("This sign-in was already answered."));
            }
            if !matches_callback(&callback, target) {
                return Err(invalid("That isn't this sign-in's callback."));
            }
            entry.used = true;
            callback.port
        };
        match login::relay_callback(port, target).await {
            Ok(reply) if reply.status < 400 => Ok(()),
            Ok(_) | Err(_) => Err(invalid("The CLI refused the sign-in. Try again.")),
        }
    }

    /// Types a code into the CLI for `from`.
    pub async fn paste(&self, id: &str, from: &str, code: &str) -> Result<(), CoreError> {
        let control = {
            let inner = self.lock();
            let entry = inner
                .entries
                .get(id)
                .ok_or_else(|| invalid("This sign-in has ended."))?;
            if entry.owner != from {
                return Err(invalid("This sign-in was started on another device."));
            }
            if entry.row.stage != LoginStage::Waiting || Instant::now() >= entry.deadline {
                return Err(invalid("This sign-in has ended."));
            }
            entry
                .control
                .clone()
                .ok_or_else(|| invalid("This sign-in has ended."))?
        };
        let (reply, answer) = oneshot::channel();
        control
            .send(Control::Paste(code.to_owned(), reply))
            .await
            .map_err(|_| invalid("This sign-in has ended."))?;
        answer
            .await
            .map_err(|_| invalid("This sign-in has ended."))?
            .map_err(|m| invalid(&m))
    }

    /// Cancels `from`'s sign-in.
    pub async fn cancel(&self, id: &str, from: &str) -> Result<(), CoreError> {
        let control = {
            let inner = self.lock();
            let entry = inner
                .entries
                .get(id)
                .ok_or_else(|| invalid("This sign-in has ended."))?;
            if entry.owner != from {
                return Err(invalid("This sign-in was started on another device."));
            }
            entry.control.clone()
        };
        match control {
            Some(control) => {
                let _ = control.send(Control::Cancel).await;
            }
            None => self.end(id, LoginStage::Cancelled, None),
        }
        Ok(())
    }
}

/// The browser's request matches the CLI's callback: the same path and
/// the `state` the CLI put in its link.
fn matches_callback(callback: &Callback, target: &str) -> bool {
    let Ok(url) = url::Url::parse(&format!("http://localhost{target}")) else {
        return false;
    };
    if url.path() != callback.path || target.len() > 8192 {
        return false;
    }
    let states: Vec<String> = url
        .query_pairs()
        .filter(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .collect();
    states.len() == 1 && states[0] == callback.state
}

/// `agent.login`: starts a CLI's login after the card is approved.
#[derive(Debug)]
pub struct LoginTool {
    logins: Arc<Logins>,
    definition: ToolDefinition,
}

impl LoginTool {
    pub fn new(logins: Arc<Logins>) -> Arc<Self> {
        Arc::new(LoginTool {
            logins,
            definition: ToolDefinition {
                name: LOGIN_TOOL.to_owned(),
                title: "Sign in an agent CLI".to_owned(),
                description: "Runs the CLI's own sign-in on this device and shows its link on \
                              the device that asked. The CLI keeps the login."
                    .to_owned(),
                risk: Risk::Confirmable,
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": {"cli": {"type": "string"}, "login": {"type": "string"}}
                }),
                annotations: None,
                always_asks: false,
            },
        })
    }
}

#[derive(Deserialize)]
struct LoginInput {
    cli: SignInCli,
    login: String,
}

#[async_trait]
impl Tool for LoginTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &serde_json::Value) -> String {
        match serde_json::from_value::<LoginInput>(input.clone()) {
            Ok(input) => format!("Sign in {} on this device", input.cli.login().title()),
            Err(_) => "Sign in an agent CLI on this device".to_owned(),
        }
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let input: LoginInput =
            serde_json::from_value(input).map_err(|e| ToolError::InvalidInput(e.to_string()))?;
        let summary = self
            .logins
            .begin(&input.login)
            .await
            .map_err(ToolError::Failed)?;
        Ok(ToolOutput {
            summary,
            detail: None,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// Fake CLIs whose status command prints `out` and exits with `code`.
    fn fake_clis(clis: &[(&str, &str, i32)]) -> (tempfile::TempDir, InstalledLogins) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        for (name, out, code) in clis {
            let path = dir.path().join(name);
            std::fs::write(
                &path,
                format!("#!/bin/sh\nprintf '%s' '{out}'\nexit {code}\n"),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let env = vec![("PATH".to_owned(), dir.path().to_string_lossy().into_owned())];
        let logins = InstalledLogins::with_env(env, Some(dir.path().to_owned()));
        (dir, logins)
    }

    #[tokio::test]
    async fn an_api_key_login_is_never_shown_as_signed_in() {
        let (_dir, logins) = fake_clis(&[
            ("codex", "Logged in using an API key - sk-proj-***", 0),
            ("claude", r#"{"loggedIn":true,"authMethod":"api_key"}"#, 0),
            ("gh", "", 1),
        ]);
        assert_eq!(logins.check(LoginCli::Codex).await, SignInState::ApiKey);
        assert_eq!(
            logins.check(LoginCli::ClaudeCode).await,
            SignInState::ApiKey
        );
        assert_eq!(logins.check(LoginCli::GitHub).await, SignInState::SignedOut);
    }

    /// `codex login status` answers on stderr (seen live).
    #[tokio::test]
    async fn a_status_on_stderr_counts() {
        let (_dir, logins) = fake_clis(&[("codex", "Logged in using ChatGPT' >&2; printf '", 0)]);
        assert_eq!(logins.check(LoginCli::Codex).await, SignInState::SignedIn);
    }

    /// A warning on stderr doesn't spoil Claude's JSON.
    #[tokio::test]
    async fn claudes_json_survives_a_warning_on_stderr() {
        let (_dir, logins) = fake_clis(&[(
            "claude",
            r#"{"loggedIn":true,"authMethod":"claude.ai"}' ; echo 'warning: update available' >&2; printf '"#,
            0,
        )]);
        assert_eq!(
            logins.check(LoginCli::ClaudeCode).await,
            SignInState::SignedIn
        );
    }

    #[tokio::test]
    async fn a_zero_exit_alone_isnt_a_login() {
        let (_dir, logins) = fake_clis(&[
            ("claude", r#"{"loggedIn":false}"#, 0),
            ("codex", "Logged in using ChatGPT", 0),
            ("gh", "", 0),
        ]);
        assert_eq!(
            logins.check(LoginCli::ClaudeCode).await,
            SignInState::SignedOut
        );
        assert_eq!(logins.check(LoginCli::Codex).await, SignInState::SignedIn);
        assert_eq!(logins.check(LoginCli::GitHub).await, SignInState::SignedIn);
    }

    fn cb() -> Callback {
        Callback {
            port: 1,
            path: "/callback".into(),
            state: "abc".into(),
        }
    }

    #[test]
    fn a_callback_must_carry_the_path_and_exactly_the_cli_state() {
        assert!(matches_callback(&cb(), "/callback?code=x&state=abc"));
        assert!(!matches_callback(&cb(), "/callback?code=x&state=abd"));
        assert!(!matches_callback(&cb(), "/callback?code=x"));
        assert!(!matches_callback(&cb(), "/callback?state=abc&state=abc"));
        assert!(!matches_callback(&cb(), "/other?state=abc"));
        assert!(!matches_callback(&cb(), "/callback/../x?state=abc"));
    }
}

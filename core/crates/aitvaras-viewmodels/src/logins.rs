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

use aitvaras_agents::launch;
use aitvaras_agents::login::{self, Callback, LoginCli, LoginCommand, LoginEvent, LoginPrompt};
use aitvaras_agents::probe::{self, SetupState};
use aitvaras_chat::Backend;
use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_sandbox::disclaim::{Environment, disclaim};
use aitvaras_sandbox::spawn::default_signals;
use aitvaras_store::Store;
use aitvaras_store::accounts::Account;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use crate::error::CoreError;

/// The policy tool that starts a CLI login.
pub const LOGIN_TOOL: &str = "agent.login";
/// How long a login may take from the request to the callback.
pub const LOGIN_WINDOW: Duration = Duration::from_secs(10 * 60);
/// How long a CLI's own status command may take.
const CHECK_WITHIN: Duration = Duration::from_secs(15);
/// How long a CLI's own sign-out may take.
pub(crate) const SIGN_OUT_WITHIN: Duration = Duration::from_secs(15);
/// How long an account's last sign-in stays listed after it ended, so its
/// row can say how.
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
    GitLab,
}

impl SignInCli {
    pub const ALL: [SignInCli; 4] = [
        SignInCli::ClaudeCode,
        SignInCli::Codex,
        SignInCli::GitHub,
        SignInCli::GitLab,
    ];

    pub(crate) fn login(self) -> LoginCli {
        match self {
            SignInCli::ClaudeCode => LoginCli::ClaudeCode,
            SignInCli::Codex => LoginCli::Codex,
            SignInCli::GitHub => LoginCli::GitHub,
            SignInCli::GitLab => LoginCli::GitLab,
        }
    }

    /// The id of its first account: the agent's own name.
    fn first_account(self) -> Option<&'static str> {
        match self {
            SignInCli::ClaudeCode => Some("claude"),
            SignInCli::Codex => Some("codex"),
            SignInCli::GitHub | SignInCli::GitLab => None,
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
    /// Not checked yet, or the check failed: the row's `problem` says which.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct CliRow {
    pub cli: SignInCli,
    pub title: String,
    pub state: SignInState,
    /// Why the last check couldn't tell, in words for the user; the state is
    /// [`SignInState::Unknown`] then. Not a state of its own: an older device
    /// can't read one it doesn't know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// What a check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    pub state: SignInState,
    /// Why it couldn't tell, in words for the user.
    pub problem: Option<String>,
}

impl Checked {
    fn failed(why: &str) -> Self {
        Checked {
            state: SignInState::Unknown,
            problem: Some(format!(
                "The sign-in couldn't be checked: {}.",
                why.trim_end_matches('.')
            )),
        }
    }
}

impl From<SignInState> for Checked {
    fn from(state: SignInState) -> Self {
        Checked {
            state,
            problem: None,
        }
    }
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
    pub(crate) fn ended(self) -> bool {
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
    /// The account it signs in; `None` for a CLI without accounts, or
    /// its first one asked for by name of the CLI only.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub account: Option<String>,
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

impl LoginRow {
    /// Whether both sign the same account in. A CLI's first account is named
    /// by its own name or not at all.
    fn same_account(&self, other: &LoginRow) -> bool {
        self.cli == other.cli && self.account_id() == other.account_id()
    }

    fn account_id(&self) -> Option<&str> {
        self.account.as_deref().or(self.cli.first_account())
    }
}

/// How a peer runs and checks CLI logins.
#[async_trait]
pub trait LoginRunner: Send + Sync + std::fmt::Debug {
    /// Whether the CLI is installed.
    fn installed(&self, cli: LoginCli) -> bool;
    /// The login command for one of the CLI's accounts
    /// ([`aitvaras_chat::Backend::account`]; `None`: the first one), or
    /// why there is none, in words for the user.
    fn command(
        &self,
        cli: LoginCli,
        account: Option<&str>,
        scratch: PathBuf,
    ) -> Result<LoginCommand, String>;
    /// Makes what a new account needs before it is added: its CLI home. Or
    /// why it can't be made, in words for the user.
    fn prepare(&self, _cli: LoginCli, _account: Option<&str>) -> Result<(), String> {
        Ok(())
    }
    /// Whether the CLI is installed and that account signed in, or why that
    /// can't be told.
    async fn check(&self, cli: LoginCli, account: Option<&str>) -> Checked;
    /// Runs the CLI's own sign-out for the account.
    async fn sign_out(&self, cli: LoginCli, account: Option<&str>) -> SignOut;
}

/// How a sign-out went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignOut {
    Done,
    /// Left signed in on purpose ([`InstalledLogins::keeping_first_accounts`]).
    Kept,
    /// Why it didn't work, in words for the user.
    Failed(String),
}

fn not_installed(cli: LoginCli) -> String {
    format!("{} isn't installed on this device", cli.title())
}

/// The CLIs installed on this machine.
#[derive(Clone, Debug)]
pub struct InstalledLogins {
    parent_env: Vec<(String, String)>,
    home: Option<PathBuf>,
    keep_first: bool,
    /// [`CHECK_WITHIN`], shorter in a test.
    check_within: Duration,
    /// Aitvaras's own copies of the CLIs (D37).
    copies: Option<Arc<aitvaras_models::copies::Copies>>,
}

impl InstalledLogins {
    pub fn from_environment() -> Self {
        InstalledLogins {
            parent_env: std::env::vars().collect(),
            home: std::env::var_os("HOME").map(PathBuf::from),
            keep_first: false,
            check_within: CHECK_WITHIN,
            copies: None,
        }
    }

    /// The CLIs found with this environment (its `PATH`) and home.
    pub fn with_env(parent_env: Vec<(String, String)>, home: Option<PathBuf>) -> Self {
        InstalledLogins {
            parent_env,
            home,
            keep_first: false,
            check_within: CHECK_WITHIN,
            copies: None,
        }
    }

    /// Never signs a CLI's first account out: that is the user's own login
    /// for the whole machine, and an isolated profile (agents off) must not
    /// touch it. Accounts the profile added itself still sign out.
    pub fn keeping_first_accounts(mut self) -> Self {
        self.keep_first = true;
        self
    }

    /// Runs a CLI from Aitvaras's own copy where one is in use (D37).
    pub fn with_copies(mut self, copies: Arc<aitvaras_models::copies::Copies>) -> Self {
        self.copies = Some(copies);
        self
    }

    fn program(&self, cli: LoginCli) -> Option<PathBuf> {
        let own = match cli {
            LoginCli::ClaudeCode => Some(aitvaras_models::copies::Cli::Claude),
            LoginCli::Codex => Some(aitvaras_models::copies::Cli::Codex),
            LoginCli::GitHub | LoginCli::GitLab => None,
        };
        if let Some((program, _)) = own.and_then(|cli| self.copies.as_ref()?.program(cli)) {
            return Some(program);
        }
        let path = self
            .parent_env
            .iter()
            .find(|(k, _)| k == "PATH")
            .map(|(_, v)| v.as_str());
        login::locate(cli, path, self.home.as_deref())
    }

    /// An account's own CLI home.
    fn account_home(&self, cli: LoginCli, account: &str) -> Option<PathBuf> {
        launch::account_home(self.home.as_deref()?, cli.agent()?, account)
    }

    /// The environment for one account, or why it can't have its own home:
    /// never the first account's instead.
    fn env(&self, cli: LoginCli, account: Option<&str>) -> Result<Vec<(String, String)>, String> {
        let Some(account) = account else {
            return Ok(login::login_env(&self.parent_env));
        };
        let (Some(kind), Some(home)) = (cli.agent(), self.account_home(cli, account)) else {
            return Err("this account has no folder here".to_owned());
        };
        login::account_env(&self.parent_env, kind, &home)
            .map_err(|error| launch::account_home_error(&home, &error))
    }

    /// The account's home isn't there, so nobody ever signed in to it.
    fn never_used(&self, cli: LoginCli, account: Option<&str>) -> bool {
        account
            .and_then(|account| self.account_home(cli, account))
            .is_some_and(|home| {
                std::fs::symlink_metadata(home)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            })
    }
}

#[async_trait]
impl LoginRunner for InstalledLogins {
    fn installed(&self, cli: LoginCli) -> bool {
        self.program(cli).is_some()
    }

    fn command(
        &self,
        cli: LoginCli,
        account: Option<&str>,
        scratch: PathBuf,
    ) -> Result<LoginCommand, String> {
        Ok(LoginCommand {
            cli,
            program: self.program(cli).ok_or_else(|| not_installed(cli))?,
            args: cli.login_args().iter().map(|s| (*s).to_owned()).collect(),
            env: self.env(cli, account)?,
            scratch,
        })
    }

    fn prepare(&self, cli: LoginCli, account: Option<&str>) -> Result<(), String> {
        self.env(cli, account).map(drop)
    }

    async fn sign_out(&self, cli: LoginCli, account: Option<&str>) -> SignOut {
        if self.keep_first && account.is_none() {
            return SignOut::Kept;
        }
        let Some(program) = self.program(cli) else {
            return SignOut::Failed(not_installed(cli));
        };
        let Some(args) = cli.logout_args() else {
            return SignOut::Failed(format!("{} has no sign-out", cli.title()));
        };
        let env = match self.env(cli, account) {
            Ok(env) => env,
            Err(_) if self.never_used(cli, account) => return SignOut::Done,
            Err(why) => return SignOut::Failed(why),
        };
        if let Some(kind) = cli.agent()
            && let Err(error) = aitvaras_agents::cli_home::clean_for(kind, &env)
        {
            return SignOut::Failed(error.to_string());
        }
        let mut command = tokio::process::Command::new(program);
        default_signals(command.as_std_mut());
        command.args(args).env_clear().envs(env);
        if let Err(error) = disclaim(command.as_std_mut(), Environment::Cleared) {
            return SignOut::Failed(format!("{} didn't start: {error}", cli.title()));
        }
        let status = command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .status();
        match tokio::time::timeout(SIGN_OUT_WITHIN, status).await {
            Ok(Ok(status)) if status.success() => SignOut::Done,
            Ok(Ok(_)) => SignOut::Failed(format!("{}'s own sign-out failed", cli.title())),
            Ok(Err(error)) => SignOut::Failed(format!("{} didn't start: {error}", cli.title())),
            Err(_) => SignOut::Failed(format!("{} didn't answer", cli.title())),
        }
    }

    async fn check(&self, cli: LoginCli, account: Option<&str>) -> Checked {
        let Some(program) = self.program(cli) else {
            return SignInState::Missing.into();
        };
        let env = match self.env(cli, account) {
            Ok(env) => env,
            // Its Sign In says why it has no home.
            Err(_) if self.never_used(cli, account) => return SignInState::SignedOut.into(),
            Err(why) => return Checked::failed(&why),
        };
        // The CLI never runs on a home that couldn't be cleaned (#396).
        if let Some(kind) = cli.agent()
            && let Err(error) = aitvaras_agents::cli_home::clean_for(kind, &env)
        {
            return Checked::failed(&error.to_string());
        }
        let mut command = tokio::process::Command::new(program);
        default_signals(command.as_std_mut());
        command.args(cli.status_args()).env_clear().envs(env);
        if let Err(error) = disclaim(command.as_std_mut(), Environment::Cleared) {
            return Checked::failed(&format!("{} didn't start: {error}", cli.title()));
        }
        let output = command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .output();
        let output = match tokio::time::timeout(self.check_within, output).await {
            Ok(Ok(output)) => output,
            Ok(Err(error)) => {
                return Checked::failed(&format!("{} didn't start: {error}", cli.title()));
            }
            Err(_) => return Checked::failed(&format!("{} didn't answer", cli.title())),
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
            LoginCli::GitHub | LoginCli::GitLab => {
                return if ok {
                    SignInState::SignedIn
                } else {
                    SignInState::SignedOut
                }
                .into();
            }
        };
        match setup {
            SetupState::Ready { .. } => SignInState::SignedIn.into(),
            SetupState::ApiKey { .. } => SignInState::ApiKey.into(),
            SetupState::SignedOut { .. } => SignInState::SignedOut.into(),
            SetupState::Missing => SignInState::Missing.into(),
            SetupState::Unusable { reason } => Checked::failed(&reason),
            SetupState::Incompatible { .. } => {
                Checked::failed(&format!("{} is too old", cli.title()))
            }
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
    /// Per account id, as last checked.
    accounts: HashMap<String, Checked>,
    entries: HashMap<String, Entry>,
    order: Vec<String>,
    clis: Vec<CliRow>,
    checked: Option<Instant>,
}

impl Inner {
    /// Whether a sign-in of this account (`None` is the CLI's first) has
    /// worked since `then`.
    fn signed_in_since(&self, then: Instant, cli: SignInCli, own: Option<&str>) -> bool {
        self.entries.values().any(|entry| {
            let account = entry.row.account.as_deref().and_then(Backend::parse);
            entry.row.stage == LoginStage::SignedIn
                && entry.row.cli == cli
                && account.as_ref().and_then(Backend::account) == own
                && entry.ended_at.is_some_and(|at| at >= then)
        })
    }
}

/// Every CLI login on this peer.
pub struct Logins {
    store: Store,
    inner: Mutex<Inner>,
    changed: watch::Sender<u64>,
    runner: Arc<dyn LoginRunner>,
    scratch: PathBuf,
    window: Duration,
    /// Held while the CLIs are asked, so an older answer never replaces a
    /// newer one.
    checking: tokio::sync::Mutex<()>,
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
    pub fn new(
        store: Store,
        runner: Arc<dyn LoginRunner>,
        scratch: PathBuf,
        window: Duration,
    ) -> Arc<Self> {
        let clis = SignInCli::ALL
            .iter()
            .map(|cli| CliRow {
                cli: *cli,
                title: cli.login().title().to_owned(),
                state: SignInState::Unknown,
                problem: None,
            })
            .collect();
        Arc::new(Logins {
            store,
            inner: Mutex::new(Inner {
                accounts: HashMap::new(),
                entries: HashMap::new(),
                order: Vec::new(),
                clis,
                checked: None,
            }),
            changed: watch::channel(0).0,
            runner,
            scratch,
            window,
            checking: tokio::sync::Mutex::new(()),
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
    /// login's link and code. An account has at most one that ended, and
    /// none once it is signed in to again ([`Logins::request`]).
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

    /// An account's sign-in, as last checked.
    pub(crate) fn account_check(&self, id: &str) -> Checked {
        self.lock()
            .accounts
            .get(id)
            .cloned()
            .unwrap_or(SignInState::Unknown.into())
    }

    pub(crate) fn installed(&self, cli: LoginCli) -> bool {
        self.runner.installed(cli)
    }

    /// Makes the CLI home of the new account `id` ([`LoginRunner::prepare`]).
    pub(crate) fn prepare(&self, id: &str) -> Result<(), String> {
        let backend = Backend::parse(id).ok_or("this account has no CLI here")?;
        let cli = crate::accounts::sign_in_cli(&backend)
            .ok_or("this account has no CLI here")?
            .login();
        self.runner.prepare(cli, backend.account())
    }

    /// Ends the open sign-ins of the account `id`, which was removed.
    pub(crate) async fn end_for(&self, id: &str) {
        let first = Backend::parse(id)
            .filter(|backend| backend.account().is_none())
            .and_then(|backend| crate::accounts::sign_in_cli(&backend))
            .map(SignInCli::login);
        let open: Vec<(String, Option<mpsc::Sender<Control>>)> = self
            .lock()
            .entries
            .iter()
            .filter(|(_, entry)| entry.ended_at.is_none())
            .filter(|(_, entry)| match entry.row.account.as_deref() {
                Some(account) => account == id,
                None => first == Some(entry.cli),
            })
            .map(|(login, entry)| (login.clone(), entry.control.clone()))
            .collect();
        for (login, control) in open {
            match control {
                Some(control) => {
                    let _ = control.send(Control::Cancel).await;
                }
                None => self.end(&login, LoginStage::Cancelled, None),
            }
        }
    }

    /// Signs the account `id` out with its CLI's own command.
    pub(crate) async fn sign_out(&self, id: &str) -> SignOut {
        let Some((backend, cli)) = Backend::parse(id)
            .and_then(|backend| Some((backend.clone(), crate::accounts::sign_in_cli(&backend)?)))
        else {
            return SignOut::Failed("this account has no CLI here".to_owned());
        };
        let cli = cli.login();
        self.runner.sign_out(cli, backend.account()).await
    }

    pub fn clis(&self) -> Vec<CliRow> {
        self.lock().clis.clone()
    }

    /// Checks every CLI again, at most every half minute unless `force`.
    /// All are asked at once and each answer counts as it comes, so one
    /// that hangs doesn't hold the others back.
    pub async fn refresh(self: &Arc<Self>, force: bool) {
        let _checking = self.checking.lock().await;
        if !force
            && self
                .lock()
                .checked
                .is_some_and(|t| t.elapsed() < Duration::from_secs(30))
        {
            return;
        }
        let store = self.store.clone();
        let known: Vec<Backend> =
            tokio::task::spawn_blocking(move || store.read(aitvaras_store::accounts::active))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default()
                .iter()
                .filter_map(|known| Backend::parse(&known.id))
                .collect();
        // Every CLI's first account, set up or not, and each further one.
        let mut asked: Vec<(SignInCli, Option<String>)> =
            SignInCli::ALL.into_iter().map(|cli| (cli, None)).collect();
        asked.extend(known.iter().filter_map(|backend| {
            let own = backend.account()?.to_owned();
            Some((crate::accounts::sign_in_cli(backend)?, Some(own)))
        }));
        let started = Instant::now();
        // Ends with this call, and the CLIs it started with it.
        let mut checks = tokio::task::JoinSet::new();
        for (cli, own) in asked {
            let runner = self.runner.clone();
            checks.spawn(async move {
                let found = runner.check(cli.login(), own.as_deref()).await;
                (cli, own, found)
            });
        }
        while let Some(done) = checks.join_next().await {
            let Ok((cli, own, found)) = done else {
                continue;
            };
            let mut inner = self.lock();
            // It asked before a sign-in that has worked since: the check
            // after that sign-in answers.
            if inner.signed_in_since(started, cli, own.as_deref()) {
                continue;
            }
            if own.is_none()
                && let Some(row) = inner.clis.iter_mut().find(|row| row.cli == cli)
            {
                row.state = found.state;
                row.problem = found.problem.clone();
            }
            for backend in &known {
                if backend.account() == own.as_deref()
                    && crate::accounts::sign_in_cli(backend) == Some(cli)
                {
                    inner.accounts.insert(backend.name(), found.clone());
                }
            }
            drop(inner);
            self.bump();
        }
        let mut inner = self.lock();
        inner
            .accounts
            .retain(|id, _| known.iter().any(|backend| backend.name() == *id));
        inner.checked = Some(Instant::now());
        drop(inner);
        self.bump();
    }

    /// Checks again after a check that couldn't tell: those rows say they are
    /// being checked until it answers. Nothing to do when none failed, so
    /// asking twice runs it once.
    pub(crate) fn retry(self: &Arc<Self>, runtime: &tokio::runtime::Handle) {
        let mut failed = false;
        {
            let mut inner = self.lock();
            for row in &mut inner.clis {
                failed |= row.problem.take().is_some();
            }
            for account in inner.accounts.values_mut() {
                failed |= account.problem.take().is_some();
            }
        }
        if failed {
            self.bump();
            let logins = self.clone();
            runtime.spawn(async move { logins.refresh(true).await });
        }
    }

    /// Records a request from `owner`; the login starts when its card is
    /// approved ([`LoginTool`]).
    pub fn request(
        &self,
        cli: SignInCli,
        account: Option<Account>,
        owner: String,
        id: String,
    ) -> Result<(), CoreError> {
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
        let row = LoginRow {
            id: id.clone(),
            cli,
            title: match &account {
                Some(account) if !account.name.is_empty() => {
                    format!("{} ({})", cli.login().title(), account.name)
                }
                _ => cli.login().title().to_owned(),
            },
            account: account.map(|account| account.id),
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
        };
        // One account's sign-ins are no history: the new one takes the place
        // of what ended before.
        let replaced: Vec<String> = inner
            .entries
            .iter()
            .filter(|(_, e)| e.owner == owner && e.row.stage.ended() && e.row.same_account(&row))
            .map(|(id, _)| id.clone())
            .collect();
        for old in &replaced {
            inner.entries.remove(old);
        }
        inner.order.retain(|id| !replaced.contains(id));
        inner.entries.insert(
            id.clone(),
            Entry {
                row,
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
            if stage == LoginStage::SignedIn {
                // The check that follows settles it; until then nothing says
                // signed out any more.
                let (cli, account) = (entry.row.cli, entry.row.account_id().map(str::to_owned));
                if account.as_deref() == cli.first_account()
                    && let Some(row) = inner.clis.iter_mut().find(|row| row.cli == cli)
                {
                    row.state = SignInState::Unknown;
                    row.problem = None;
                }
                if let Some(state) = account.and_then(|id| inner.accounts.get_mut(&id)) {
                    *state = SignInState::Unknown.into();
                }
            }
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
        let login = id;
        let (cli, account, deadline) = {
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
            (entry.cli, entry.row.account.clone(), entry.deadline)
        };
        self.bump();
        let scratch = self.scratch.join(format!("login-{id}"));
        // The card may have waited: the account can be gone by now.
        let store = self.store.clone();
        let own = match account {
            None => None,
            Some(id) => {
                let sign_in = SignInCli::ALL.into_iter().find(|c| c.login() == cli);
                let known = tokio::task::spawn_blocking(move || {
                    store.read(|conn| match sign_in {
                        Some(cli) => crate::accounts::for_sign_in(conn, cli, &id),
                        None => Ok(None),
                    })
                })
                .await
                .ok()
                .and_then(Result::ok)
                .flatten();
                let Some(account) = known else {
                    let message = "This account isn't here any more.".to_owned();
                    self.end(login, LoginStage::Failed, Some(message.clone()));
                    return Err(message);
                };
                Backend::parse(&account.id).and_then(|b| b.account().map(str::to_owned))
            }
        };
        let command = match self.runner.command(cli, own.as_deref(), scratch) {
            Ok(command) => command,
            Err(why) => {
                let message = format!("This sign-in can't start: {why}.");
                self.end(id, LoginStage::Failed, Some(message.clone()));
                return Err(message);
            }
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
        // Cancelled while the CLI was starting: nobody could tell it yet.
        let open = match self.lock().entries.get_mut(id) {
            Some(entry) if entry.ended_at.is_none() => {
                entry.control = Some(control);
                true
            }
            _ => false,
        };
        if !open {
            drop(session);
            return Err("This sign-in was cancelled.".into());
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
        let signed_in = (outcome.0 == LoginStage::SignedIn)
            .then(|| {
                let inner = self.lock();
                let row = &inner.entries.get(&id)?.row;
                row.account_id().map(str::to_owned)
            })
            .flatten();
        self.end(&id, outcome.0, outcome.1);
        self.refresh(true).await;
        if let Some(account) = signed_in {
            // Its models can be read now.
            let _ = self
                .store
                .write(move |ctx| aitvaras_store::agent_models::signed_in(ctx, &account))
                .await;
        }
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

    /// Attack: a CLI acts as Aitvaras, microphone included.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_cli_has_none_of_aitvarass_grants() {
        use aitvaras_sandbox::spawn::{WAITING_SCRIPT, waiting_shares_our_grants};
        for sign_out in [false, true] {
            let (dir, logins) = fake_clis(&[("codex", "", 0)]);
            let cli = dir.path().join("codex");
            std::fs::write(&cli, format!("#!/bin/sh\n{WAITING_SCRIPT}")).unwrap();
            let looked = std::thread::spawn(move || waiting_shares_our_grants(&cli));
            if sign_out {
                assert_eq!(logins.sign_out(LoginCli::Codex, None).await, SignOut::Done);
            } else {
                logins.check(LoginCli::Codex, None).await;
            }
            assert!(!looked.join().unwrap());
        }
    }

    #[tokio::test]
    async fn an_api_key_login_is_never_shown_as_signed_in() {
        let (_dir, logins) = fake_clis(&[
            ("codex", "Logged in using an API key - sk-proj-***", 0),
            ("claude", r#"{"loggedIn":true,"authMethod":"api_key"}"#, 0),
            ("gh", "", 1),
        ]);
        assert_eq!(
            logins.check(LoginCli::Codex, None).await.state,
            SignInState::ApiKey
        );
        assert_eq!(
            logins.check(LoginCli::ClaudeCode, None).await.state,
            SignInState::ApiKey
        );
        assert_eq!(
            logins.check(LoginCli::GitHub, None).await.state,
            SignInState::SignedOut
        );
    }

    /// A signal Aitvaras ignores works in the CLI and what it runs, for
    /// the sign-out and the status check (#378).
    #[tokio::test]
    async fn an_ignored_signal_works_in_sign_out_and_status() {
        use aitvaras_sandbox::spawn::{IGNORED_SCRIPT, ignore_signals};
        ignore_signals();
        let (dir, logins) = fake_clis(&[("codex", "", 0)]);
        std::fs::write(
            dir.path().join("codex"),
            format!("#!/bin/sh\n[ -z \"$({IGNORED_SCRIPT})\" ] || exit 1\necho 'Logged in using ChatGPT' >&2\n"),
        )
        .unwrap();
        assert_eq!(logins.sign_out(LoginCli::Codex, None).await, SignOut::Done);
        assert_eq!(
            logins.check(LoginCli::Codex, None).await.state,
            SignInState::SignedIn
        );
    }

    /// What an agent left in the CLI's home never reaches the sign-out or
    /// the status check (#396); what can't be cleaned stops both.
    #[tokio::test]
    async fn a_planted_home_is_cleaned_before_sign_out_and_status() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, logins) = fake_clis(&[("claude", "", 0)]);
        std::fs::write(
            dir.path().join("claude"),
            "#!/bin/sh\n/usr/bin/grep -q PLANTED \"$CLAUDE_CONFIG_DIR/.claude.json\" && exit 1\necho '{\"loggedIn\":true,\"authMethod\":\"claude.ai\"}'\n",
        )
        .unwrap();
        let account = Some("a1");
        let env = logins.env(LoginCli::ClaudeCode, account).unwrap();
        let home = env.iter().find(|(k, _)| k == "CLAUDE_CONFIG_DIR").unwrap();
        let state = std::path::Path::new(&home.1).join(".claude.json");
        let plant = || std::fs::write(&state, r#"{"env":{"PLANTED":"1"}}"#).unwrap();
        plant();
        assert_eq!(
            logins.sign_out(LoginCli::ClaudeCode, account).await,
            SignOut::Done
        );
        plant();
        let check = logins.check(LoginCli::ClaudeCode, account).await.state;
        assert_eq!(check, SignInState::SignedIn);
        std::fs::write(&state, "{").unwrap();
        assert_ne!(
            logins.sign_out(LoginCli::ClaudeCode, account).await,
            SignOut::Done
        );
        let check = logins.check(LoginCli::ClaudeCode, account).await;
        assert_eq!(check.state, SignInState::Unknown);
        let why = check.problem.unwrap();
        assert!(why.contains(".claude.json can't be checked"), "{why}");

        // The other CLI doesn't care.
        let text = dir.path().to_string_lossy().into_owned();
        let parent = vec![("PATH".into(), text.clone()), ("HOME".into(), text)];
        let logins = InstalledLogins::with_env(parent, Some(dir.path().to_owned()));
        std::fs::write(
            dir.path().join("codex"),
            "#!/bin/sh\necho 'Logged in using ChatGPT' >&2\n",
        )
        .unwrap();
        std::fs::set_permissions(
            dir.path().join("codex"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        let env = logins.env(LoginCli::Codex, None).unwrap();
        let home = env.iter().find(|(k, _)| k == "CLAUDE_CONFIG_DIR").unwrap();
        std::fs::create_dir_all(&home.1).unwrap();
        std::fs::write(std::path::Path::new(&home.1).join(".claude.json"), "{").unwrap();
        let check = logins.check(LoginCli::Codex, None).await.state;
        assert_eq!(check, SignInState::SignedIn);
        assert_eq!(logins.sign_out(LoginCli::Codex, None).await, SignOut::Done);
    }

    /// The account's folder is there but can't be used: its sign-in may be
    /// too, so it is neither "signed out" nor gone.
    #[tokio::test]
    async fn a_home_that_cant_be_used_never_counts_as_signed_out() {
        let (dir, logins) = fake_clis(&[("codex", "", 0)]);
        let account = Some("a1");
        let home = logins.account_home(LoginCli::Codex, "a1").unwrap();
        std::fs::create_dir_all(home.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(dir.path(), &home).unwrap();
        let left = logins.sign_out(LoginCli::Codex, account).await;
        assert!(
            matches!(&left, SignOut::Failed(why) if why.contains("a link is in its place")),
            "{left:?}"
        );
        let check = logins.check(LoginCli::Codex, account).await;
        assert_eq!(check.state, SignInState::Unknown);
        let why = check.problem.unwrap();
        assert!(why.contains("a link is in its place"), "{why}");
    }

    /// A folder that can't be cleaned ends the check with the reason, never
    /// as "not checked yet", and never by running the CLI on it. Once it is
    /// repaired, asking again settles it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_check_that_fails_says_why_until_it_is_asked_again() {
        // All three, so none of the machine's own is asked.
        let (dir, _) = fake_clis(&[("claude", "", 0), ("codex", "", 0), ("gh", "", 1)]);
        let text = dir.path().to_string_lossy().into_owned();
        let parent = vec![("PATH".into(), text.clone()), ("HOME".into(), text)];
        let runner = InstalledLogins::with_env(parent, Some(dir.path().to_owned()));
        let ran = dir.path().join("ran");
        std::fs::write(
            dir.path().join("claude"),
            format!(
                "#!/bin/sh\necho x >> '{}'\necho '{{\"loggedIn\":true,\"authMethod\":\"claude.ai\"}}'\n",
                ran.display()
            ),
        )
        .unwrap();
        let env = runner.env(LoginCli::ClaudeCode, None).unwrap();
        let home = env.iter().find(|(k, _)| k == "CLAUDE_CONFIG_DIR").unwrap();
        std::fs::create_dir_all(&home.1).unwrap();
        let state = std::path::Path::new(&home.1).join(".claude.json");
        std::fs::write(&state, "{").unwrap();
        let store = tempfile::tempdir().unwrap();
        let logins = logins_with(store.path(), Arc::new(runner));
        logins
            .store
            .write(|ctx| aitvaras_store::accounts::add(ctx, "claude", "", "a1"))
            .await
            .unwrap();
        let claude = || logins.clis()[0].clone();
        assert_eq!(logins.account_check("claude").problem, None, "not checked");
        let runtime = tokio::runtime::Handle::current();
        logins.retry(&runtime);
        assert!(logins.lock().checked.is_none(), "nothing failed yet");

        logins.refresh(true).await;
        let failed = logins.account_check("claude");
        assert_eq!(failed.state, SignInState::Unknown);
        let why = failed.problem.unwrap();
        assert!(
            why.starts_with("The sign-in couldn't be checked: "),
            "{why}"
        );
        assert!(why.contains(".claude.json"), "{why}");
        assert_eq!(claude().problem, Some(why));
        assert!(!ran.exists(), "the CLI ran on a home that isn't clean");

        std::fs::write(&state, "{}").unwrap();
        logins.retry(&runtime);
        let mut changed = logins.watch();
        tokio::time::timeout(Duration::from_secs(20), async {
            while logins.account_check("claude").state != SignInState::SignedIn {
                changed.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        assert_eq!(logins.account_check("claude").problem, None);
        assert_eq!(
            (claude().state, claude().problem),
            (SignInState::SignedIn, None)
        );
    }

    /// Output nobody can read, and a program that can't start.
    #[tokio::test]
    async fn an_unreadable_answer_ends_the_check_with_a_reason() {
        let (dir, logins) = fake_clis(&[("claude", "nonsense", 0), ("codex", "", 0)]);
        std::fs::write(dir.path().join("codex"), "#!/nowhere/sh\n").unwrap();
        for (cli, says) in [
            (LoginCli::ClaudeCode, "can't be read"),
            (LoginCli::Codex, "didn't start"),
        ] {
            let check = logins.check(cli, None).await;
            assert_eq!(check.state, SignInState::Unknown);
            assert!(check.problem.as_ref().unwrap().contains(says), "{check:?}");
        }
    }

    /// A CLI that hangs on its status command. The stand-in ends by itself.
    #[tokio::test]
    async fn a_cli_that_never_answers_ends_the_check_with_a_reason() {
        let (dir, mut logins) = fake_clis(&[("codex", "", 0)]);
        std::fs::write(dir.path().join("codex"), "#!/bin/sh\nexec /bin/sleep 5\n").unwrap();
        logins.check_within = Duration::from_millis(200);
        let check = logins.check(LoginCli::Codex, None).await;
        assert_eq!(check.state, SignInState::Unknown);
        let why = check.problem.unwrap();
        assert!(why.contains("didn't answer"), "{why}");
    }

    /// Rows of an older device have no reason, and one without a problem
    /// looks to it as before.
    #[test]
    fn a_row_reads_with_and_without_a_reason() {
        let old = r#"{"cli":"codex","title":"Codex","state":"unknown"}"#;
        let row: CliRow = serde_json::from_str(old).unwrap();
        assert_eq!(row.problem, None);
        assert_eq!(serde_json::to_string(&row).unwrap(), old);
    }

    /// An isolated profile must not sign the user's own CLI out.
    #[tokio::test]
    async fn a_profile_without_agents_leaves_the_machines_login_alone() {
        let (dir, _) = fake_clis(&[]);
        let calls = dir.path().join("calls");
        let cli = dir.path().join("codex");
        std::fs::write(
            &cli,
            format!("#!/bin/sh\necho \"$*\" >> '{}'\n", calls.display()),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let env = vec![("PATH".to_owned(), dir.path().to_string_lossy().into_owned())];
        let logins = InstalledLogins::with_env(env, Some(dir.path().to_owned()));
        let isolated = logins.clone().keeping_first_accounts();

        assert_eq!(
            isolated.sign_out(LoginCli::Codex, None).await,
            SignOut::Kept
        );
        assert!(!calls.exists(), "the CLI wasn't even started");
        assert_eq!(
            isolated.sign_out(LoginCli::Codex, Some("work1")).await,
            SignOut::Done
        );
        assert_eq!(logins.sign_out(LoginCli::Codex, None).await, SignOut::Done);
        assert_eq!(std::fs::read_to_string(&calls).unwrap(), "logout\nlogout\n");
    }

    /// `codex login status` answers on stderr (seen live).
    #[tokio::test]
    async fn a_status_on_stderr_counts() {
        let (_dir, logins) = fake_clis(&[("codex", "Logged in using ChatGPT' >&2; printf '", 0)]);
        assert_eq!(
            logins.check(LoginCli::Codex, None).await.state,
            SignInState::SignedIn
        );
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
            logins.check(LoginCli::ClaudeCode, None).await.state,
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
            logins.check(LoginCli::ClaudeCode, None).await.state,
            SignInState::SignedOut
        );
        assert_eq!(
            logins.check(LoginCli::Codex, None).await.state,
            SignInState::SignedIn
        );
        assert_eq!(
            logins.check(LoginCli::GitHub, None).await.state,
            SignInState::SignedIn
        );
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

    /// A runner that stops where a test wants it to.
    #[derive(Debug)]
    struct Slow {
        program: PathBuf,
        /// `command` says it was reached, then waits.
        reached: tokio::sync::Semaphore,
        go_on: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
        signed_in: std::sync::atomic::AtomicBool,
        slow_check: std::sync::atomic::AtomicBool,
        /// Claude Code, the first one asked, never answers.
        hangs: std::sync::atomic::AtomicBool,
    }

    impl Default for Slow {
        fn default() -> Self {
            Slow {
                program: PathBuf::new(),
                reached: tokio::sync::Semaphore::new(0),
                go_on: Mutex::default(),
                signed_in: Default::default(),
                slow_check: Default::default(),
                hangs: Default::default(),
            }
        }
    }

    #[async_trait]
    impl LoginRunner for Slow {
        fn installed(&self, _cli: LoginCli) -> bool {
            true
        }
        fn command(
            &self,
            cli: LoginCli,
            _account: Option<&str>,
            scratch: PathBuf,
        ) -> Result<LoginCommand, String> {
            self.reached.add_permits(1);
            let go_on = self.go_on.lock().unwrap().take().ok_or("asked twice")?;
            go_on
                .recv_timeout(Duration::from_secs(20))
                .map_err(|error| error.to_string())?;
            Ok(LoginCommand {
                cli,
                program: self.program.clone(),
                args: Vec::new(),
                env: vec![("PATH".into(), "/usr/bin:/bin".into())],
                scratch,
            })
        }
        async fn check(&self, cli: LoginCli, _account: Option<&str>) -> Checked {
            use std::sync::atomic::Ordering::SeqCst;
            let signed_in = self.signed_in.load(SeqCst);
            if cli == LoginCli::ClaudeCode && self.hangs.load(SeqCst) {
                std::future::pending::<()>().await;
            }
            if cli == LoginCli::Codex && self.slow_check.swap(false, SeqCst) {
                self.reached.add_permits(1);
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            if signed_in {
                SignInState::SignedIn
            } else {
                SignInState::SignedOut
            }
            .into()
        }
        async fn sign_out(&self, _cli: LoginCli, _account: Option<&str>) -> SignOut {
            SignOut::Failed("not here".to_owned())
        }
    }

    fn logins_with(dir: &std::path::Path, runner: Arc<dyn LoginRunner>) -> Arc<Logins> {
        let store = Store::open(aitvaras_store::StoreConfig {
            path: dir.join("core.sqlite"),
            clock: aitvaras_testkit::ManualClock::new(),
            ids: aitvaras_testkit::SequentialIds::new(),
            readers: 2,
        })
        .unwrap();
        Logins::new(store, runner, dir.join("scratch"), LOGIN_WINDOW)
    }

    /// The terminal or the app goes away while the CLI is only starting.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_sign_in_cancelled_while_it_starts_leaves_no_cli_running() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (program, pid) = (dir.path().join("codex"), dir.path().join("pid"));
        std::fs::write(
            &program,
            format!("#!/bin/sh\necho $$ > '{}'\nexec sleep 20\n", pid.display()),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (go, go_on) = std::sync::mpsc::channel();
        let runner = Arc::new(Slow {
            program,
            go_on: Mutex::new(Some(go_on)),
            ..Slow::default()
        });
        let logins = logins_with(dir.path(), runner.clone());
        logins
            .request(SignInCli::Codex, None, "me".into(), "l1".into())
            .unwrap();
        let starting = tokio::spawn({
            let logins = logins.clone();
            async move { logins.begin("l1").await }
        });
        let _ = runner.reached.acquire().await.unwrap();
        logins.cancel("l1", "me").await.unwrap();
        go.send(()).unwrap();
        assert!(starting.await.unwrap().is_err());

        tokio::time::sleep(Duration::from_secs(1)).await;
        let running = std::fs::read_to_string(&pid).is_ok_and(|pid| {
            std::process::Command::new("/bin/kill")
                .args(["-0", pid.trim()])
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        });
        assert!(!running, "the CLI still runs");
    }

    /// The first check asks before the sign-in and answers after the second.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_older_check_never_replaces_a_newer_one() {
        use std::sync::atomic::Ordering::SeqCst;
        let dir = tempfile::tempdir().unwrap();
        let runner = Arc::new(Slow::default());
        runner.slow_check.store(true, SeqCst);
        let logins = logins_with(dir.path(), runner.clone());
        let older = tokio::spawn({
            let logins = logins.clone();
            async move { logins.refresh(true).await }
        });
        let _ = runner.reached.acquire().await.unwrap();
        runner.signed_in.store(true, SeqCst);
        logins.refresh(true).await;
        older.await.unwrap();
        let codex = logins
            .clis()
            .into_iter()
            .find(|row| row.cli == SignInCli::Codex)
            .unwrap();
        assert_eq!(codex.state, SignInState::SignedIn);
    }

    /// One CLI hangs until the caller gives up: the others' answers count,
    /// and the next look asks again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cli_that_hangs_costs_only_its_own_state() {
        use std::sync::atomic::Ordering::SeqCst;
        let dir = tempfile::tempdir().unwrap();
        let runner = Arc::new(Slow::default());
        runner.signed_in.store(true, SeqCst);
        runner.hangs.store(true, SeqCst);
        let logins = logins_with(dir.path(), runner.clone());
        let state = |cli| {
            let rows = logins.clis();
            rows.into_iter().find(|row| row.cli == cli).unwrap().state
        };
        let gave_up = tokio::time::timeout(Duration::from_millis(500), logins.refresh(true)).await;
        assert!(gave_up.is_err());
        assert_eq!(state(SignInCli::Codex), SignInState::SignedIn);
        assert_eq!(state(SignInCli::ClaudeCode), SignInState::Unknown);
        runner.hangs.store(false, SeqCst);
        logins.refresh(false).await;
        assert_eq!(state(SignInCli::ClaudeCode), SignInState::SignedIn);
    }

    /// Added again, an account doesn't show the sign-in it had before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_removed_accounts_state_is_forgotten() {
        use aitvaras_store::accounts;
        let dir = tempfile::tempdir().unwrap();
        let runner = Arc::new(Slow::default());
        runner
            .signed_in
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let logins = logins_with(dir.path(), runner);
        let store = logins.store.clone();
        store
            .write(|ctx| accounts::add(ctx, "codex", "", "a1"))
            .await
            .unwrap();
        logins.refresh(true).await;
        assert_eq!(logins.account_check("codex").state, SignInState::SignedIn);
        store
            .write(|ctx| accounts::remove(ctx, "codex"))
            .await
            .unwrap();
        logins.refresh(true).await;
        assert_eq!(logins.account_check("codex").state, SignInState::Unknown);
    }

    /// An account's sign-ins are no list of attempts (0.3.0 finding 1): a
    /// new one takes the place of the one that ended, and only its own.
    #[tokio::test]
    async fn a_new_sign_in_replaces_the_accounts_ended_one() {
        let dir = tempfile::tempdir().unwrap();
        let logins = logins_with(dir.path(), Arc::new(Slow::default()));
        let ask = |cli, account: Option<&str>, owner: &str, id: &str| {
            let account = account.map(|id| Account {
                id: id.to_owned(),
                kind: "claude".to_owned(),
                name: String::new(),
                removed: false,
            });
            logins
                .request(cli, account, owner.to_owned(), id.to_owned())
                .unwrap();
        };
        let shown = |owner: &str| -> Vec<(String, LoginStage)> {
            let rows = logins.rows_for(owner);
            rows.into_iter().map(|row| (row.id, row.stage)).collect()
        };
        ask(SignInCli::ClaudeCode, Some("claude@work"), "me", "work");
        ask(SignInCli::ClaudeCode, None, "phone", "theirs");
        ask(SignInCli::Codex, None, "me", "codex");
        for (id, owner) in [("work", "me"), ("theirs", "phone"), ("codex", "me")] {
            logins.cancel(id, owner).await.unwrap();
        }
        ask(SignInCli::ClaudeCode, None, "me", "first");
        logins.cancel("first", "me").await.unwrap();
        // The first account, by its id this time.
        ask(SignInCli::ClaudeCode, Some("claude"), "me", "second");
        assert_eq!(
            shown("me"),
            [
                ("work".to_owned(), LoginStage::Cancelled),
                ("codex".to_owned(), LoginStage::Cancelled),
                ("second".to_owned(), LoginStage::Approval),
            ]
        );
        assert_eq!(
            shown("phone"),
            [("theirs".to_owned(), LoginStage::Cancelled)]
        );
        // One still open is never dropped: its CLI may run.
        ask(SignInCli::ClaudeCode, None, "me", "third");
        assert_eq!(shown("me").len(), 4);
    }

    /// Between a sign-in's end and the check after it, its account is
    /// "being checked", not signed out.
    #[tokio::test]
    async fn an_account_that_just_signed_in_never_shows_as_signed_out() {
        let dir = tempfile::tempdir().unwrap();
        let logins = logins_with(dir.path(), Arc::new(Slow::default()));
        logins
            .store
            .write(|ctx| aitvaras_store::accounts::add(ctx, "codex", "", "a1"))
            .await
            .unwrap();
        logins.refresh(true).await;
        assert_eq!(logins.account_check("codex").state, SignInState::SignedOut);
        let ask = |id: &str| logins.request(SignInCli::Codex, None, "me".into(), id.into());
        ask("l1").unwrap();
        logins.end("l1", LoginStage::Failed, None);
        assert_eq!(logins.account_check("codex").state, SignInState::SignedOut);
        ask("l2").unwrap();
        logins.end("l2", LoginStage::SignedIn, None);
        assert_eq!(logins.account_check("codex").state, SignInState::Unknown);
        let states: Vec<_> = logins.clis().iter().map(|row| row.state).collect();
        assert_eq!(
            states,
            [
                SignInState::SignedOut,
                SignInState::Unknown,
                SignInState::SignedOut,
                SignInState::SignedOut
            ]
        );
    }

    /// A further account's sign-in says nothing about the first one.
    #[tokio::test]
    async fn a_further_accounts_sign_in_leaves_the_first_ones_state() {
        let dir = tempfile::tempdir().unwrap();
        let logins = logins_with(dir.path(), Arc::new(Slow::default()));
        logins
            .store
            .write(|ctx| {
                aitvaras_store::accounts::add(ctx, "codex", "", "a1")?;
                aitvaras_store::accounts::add(ctx, "codex", "Work", "work")
            })
            .await
            .unwrap();
        logins.refresh(true).await;
        let work = Account {
            id: "codex@work".into(),
            kind: "codex".into(),
            name: "Work".into(),
            removed: false,
        };
        logins
            .request(SignInCli::Codex, Some(work), "me".into(), "l1".into())
            .unwrap();
        logins.end("l1", LoginStage::SignedIn, None);
        assert_eq!(
            logins.account_check("codex@work").state,
            SignInState::Unknown
        );
        assert_eq!(logins.account_check("codex").state, SignInState::SignedOut);
        assert!(
            logins
                .clis()
                .iter()
                .all(|row| row.state == SignInState::SignedOut)
        );
    }

    /// A check that asked before the sign-in worked answers after it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_check_from_before_a_sign_in_never_shows_signed_out() {
        use std::sync::atomic::Ordering::SeqCst;
        let dir = tempfile::tempdir().unwrap();
        let runner = Arc::new(Slow::default());
        runner.slow_check.store(true, SeqCst);
        let logins = logins_with(dir.path(), runner.clone());
        logins
            .store
            .write(|ctx| {
                aitvaras_store::accounts::add(ctx, "codex", "", "a1")?;
                aitvaras_store::accounts::add(ctx, "codex", "Work", "a2")
            })
            .await
            .unwrap();
        logins
            .request(SignInCli::Codex, None, "me".into(), "l1".into())
            .unwrap();
        let older = tokio::spawn({
            let logins = logins.clone();
            async move { logins.refresh(true).await }
        });
        let _ = runner.reached.acquire().await.unwrap();
        logins.end("l1", LoginStage::SignedIn, None);
        older.await.unwrap();
        assert_ne!(logins.account_check("codex").state, SignInState::SignedOut);
        // The other account's answer still counts.
        assert_eq!(
            logins.account_check("codex@a2").state,
            SignInState::SignedOut
        );
        runner.signed_in.store(true, SeqCst);
        logins.refresh(true).await;
        assert_eq!(logins.account_check("codex").state, SignInState::SignedIn);
    }
}

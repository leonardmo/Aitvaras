//! The agents set up on a device and their accounts (#344): adding,
//! renaming, removing and signing in, each in the account's own CLI home.

#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_agents::launch::ModelAccess;
use aitvaras_agents::{Agent, AgentKind, ModelInfo, SessionStart};
use aitvaras_chat::{Backend, LaunchError, LaunchMode, Launcher, LocalModels, Offer};
use aitvaras_model::ProjectId;
use aitvaras_testkit::RecordingNotifier;
use aitvaras_viewmodels::logins::{InstalledLogins, LoginStage, SignInCli, SignInState};
use aitvaras_viewmodels::{
    AgentPick, AgentSource, AgentsListener, AgentsView, ChatAgent, Core, CoreConfig, CoreError,
};
use async_trait::async_trait;

/// A CLI that keeps its sign-in as a file in its own home and notes every
/// call with the home it got.
const FAKE_CLI: &str = r#"#!/bin/sh
home="$CLAUDE_CONFIG_DIR"
[ "$(basename "$0")" = codex ] && home="$CODEX_HOME"
echo "$(basename "$0") $* @ $home" >> "$HOME/calls"
case "$*" in
  "auth status --json")
    if [ -f "$home/signed-in" ]; then
      echo '{"loggedIn":true,"authMethod":"claude.ai"}'
    else
      echo '{"loggedIn":false}'; exit 1
    fi ;;
  "login status")
    if [ -f "$home/signed-in" ]; then echo "Logged in using ChatGPT"; else echo "Not logged in"; exit 1; fi ;;
  "auth login")
    echo "https://claude.invalid/oauth/authorize?paste"
    touch "$home/signed-in" ;;
  "auth logout"|"logout")
    [ -f "$HOME/logout-fails" ] && exit 1
    rm -f "$home/signed-in" ;;
esac
"#;

struct Agents(Mutex<Option<AgentsView>>);

impl AgentsListener for Agents {
    fn on_agents(&self, agents: AgentsView) {
        *self.0.lock().unwrap() = Some(agents);
    }
}

struct Device {
    core: Arc<Core>,
    home: PathBuf,
    seen: Arc<Agents>,
    _screen: aitvaras_viewmodels::Subscription,
    _dir: tempfile::TempDir,
}

fn install(home: &Path, cli: &str) {
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let path = bin.join(cli);
    std::fs::write(&path, FAKE_CLI).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

async fn device(clis: &[&str]) -> Device {
    device_with(clis, None, None).await
}

/// A device whose sign-ins stay open for `window`.
async fn device_with_window(clis: &[&str], window: Option<Duration>) -> Device {
    device_with(clis, window, None).await
}

async fn device_with(
    clis: &[&str],
    window: Option<Duration>,
    launcher: Option<Arc<dyn Launcher>>,
) -> Device {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    std::fs::create_dir(&home).unwrap();
    for cli in clis {
        install(&home, cli);
    }
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.home = Some(home.clone());
    config.agents = match launcher {
        Some(launcher) => AgentSource::Custom {
            launcher,
            input_ids: Arc::new(aitvaras_model::RandomIds),
        },
        None => AgentSource::Disabled,
    };
    let path = format!("{}:/usr/bin:/bin", home.join("bin").display());
    let env = vec![
        ("PATH".to_owned(), path),
        ("HOME".to_owned(), home.to_string_lossy().into_owned()),
    ];
    config.logins = Some(Arc::new(InstalledLogins::with_env(env, Some(home.clone()))));
    if let Some(window) = window {
        config.login_window = window;
    }
    let core = Core::open(config, RecordingNotifier::new()).await.unwrap();
    let seen = Arc::new(Agents(Mutex::new(None)));
    let screen = core.subscribe_agents(seen.clone());
    Device {
        core,
        home,
        seen,
        _screen: screen,
        _dir: dir,
    }
}

impl Device {
    async fn until<T>(&self, what: &str, check: impl Fn(&AgentsView) -> Option<T>) -> T {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(found) = self.seen.0.lock().unwrap().as_ref().and_then(&check) {
                return found;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for {what}: {:?}",
                self.seen.0.lock().unwrap()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn start(&self, project: &str, on: AgentPick, model: &str) -> Result<String, CoreError> {
        let model = Some(model.to_owned());
        self.core
            .start_chat_with(project, on, "Hello", None, false, &[], model, None)
            .await
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.home.join("calls")).unwrap_or_default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_device_has_no_agents_and_adds_only_installed_ones() {
    let d = device(&["claude"]).await;
    let clis = d
        .until("the CLIs", |v| {
            let known = v.clis.iter().all(|c| c.state != SignInState::Unknown);
            (known && v.accounts.is_empty()).then(|| v.clis.clone())
        })
        .await;
    let state = |cli| clis.iter().find(|c| c.cli == cli).unwrap().state;
    assert_eq!(state(SignInCli::ClaudeCode), SignInState::SignedOut);

    d.core
        .add_agent(ChatAgent::ClaudeCode, "", None)
        .await
        .unwrap();
    let row = d.until("the agent", |v| v.accounts.first().cloned()).await;
    assert_eq!(
        (row.id.as_str(), row.title.as_str()),
        ("claude", "Claude Code")
    );
    if state(SignInCli::Codex) == SignInState::Missing {
        // A machine with Codex in a usual folder still finds it.
        let refused = d.core.add_agent(ChatAgent::Codex, "", None).await;
        assert!(matches!(refused, Err(CoreError::Invalid { .. })));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_account_signs_in_and_out_in_its_own_home() {
    let d = device(&["claude", "codex"]).await;
    d.core
        .add_agent(ChatAgent::ClaudeCode, "", None)
        .await
        .unwrap();
    d.core
        .add_agent(ChatAgent::ClaudeCode, "Work", None)
        .await
        .unwrap();
    let work = d
        .until("both accounts", |v| {
            v.accounts.iter().find(|a| a.name == "Work").cloned()
        })
        .await;
    assert_eq!(work.title, "Claude Code (Work)");
    assert!(work.id.starts_with("claude@"));
    let own = d
        .home
        .join(".aitvaras/accounts")
        .join(work.id.replace('@', "-"));

    let login = d
        .core
        .start_login(SignInCli::ClaudeCode, Some(work.id.clone()))
        .await
        .unwrap();
    d.until("the sign-in", |v| {
        let row = v.logins.iter().find(|l| l.id == login)?;
        assert_eq!(row.account.as_deref(), Some(work.id.as_str()));
        assert_eq!(row.title, "Claude Code (Work)");
        (row.stage == LoginStage::SignedIn).then_some(())
    })
    .await;
    // Only the one that was asked for.
    d.until("the states", |v| {
        let state = |id: &str| v.accounts.iter().find(|a| a.id == id).map(|a| a.state);
        (state(&work.id) == Some(SignInState::SignedIn)
            && state("claude") == Some(SignInState::SignedOut))
        .then_some(())
    })
    .await;
    assert!(own.join("signed-in").exists());
    assert!(!d.home.join(".aitvaras/claude/signed-in").exists());
    let mode = std::fs::metadata(&own).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0, "only this user reads an account's home");
    let logins: Vec<String> = d
        .calls()
        .lines()
        .filter(|l| l.contains("auth login"))
        .map(str::to_owned)
        .collect();
    assert_eq!(logins, [format!("claude auth login @ {}", own.display())]);

    d.core.rename_agent(&work.id, "Office", None).await.unwrap();
    d.until("the new name", |v| {
        v.accounts.iter().find(|a| a.name == "Office").map(|_| ())
    })
    .await;
    d.core.remove_agent(&work.id, None).await.unwrap();
    d.until("the removal", |v| (v.accounts.len() == 1).then_some(()))
        .await;
    assert!(!own.join("signed-in").exists(), "signed out");
    assert!(
        d.calls()
            .contains(&format!("claude auth logout @ {}", own.display()))
    );
}

/// A sign-in never falls back to another account: not for a removed one,
/// one of another CLI, or a made-up name.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_for_an_unknown_account_starts_nothing() {
    let d = device(&["claude", "codex"]).await;
    d.core
        .add_agent(ChatAgent::ClaudeCode, "", None)
        .await
        .unwrap();
    d.core
        .add_agent(ChatAgent::ClaudeCode, "Work", None)
        .await
        .unwrap();
    let work = d
        .until("the account", |v| {
            v.accounts.iter().find(|a| a.name == "Work").cloned()
        })
        .await;
    d.core.remove_agent(&work.id, None).await.unwrap();
    for (cli, account) in [
        (SignInCli::ClaudeCode, work.id.as_str()),
        (SignInCli::Codex, "claude"),
        (SignInCli::ClaudeCode, "claude@../../.claude"),
        (SignInCli::GitHub, "claude"),
        (SignInCli::ClaudeCode, ""),
    ] {
        let refused = d.core.start_login(cli, Some(account.to_owned())).await;
        assert!(refused.is_err(), "{cli:?} {account}");
    }
    assert!(!d.calls().contains("auth login"), "{}", d.calls());
    for account in [work.id.as_str(), "nobody", "claude@../x"] {
        assert!(d.core.rename_agent(account, "x", None).await.is_err());
        assert!(d.core.remove_agent(account, None).await.is_err());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_works_when_the_sign_out_fails_and_says_so() {
    let d = device(&["claude"]).await;
    d.core
        .add_agent(ChatAgent::ClaudeCode, "", None)
        .await
        .unwrap();
    d.until("the agent", |v| v.accounts.first().cloned()).await;
    std::fs::write(d.home.join("logout-fails"), "").unwrap();
    // The one who removed it reads it at once, not only in the log.
    let told = d.core.remove_agent("claude", None).await.unwrap_err();
    let told = told.to_string();
    assert!(told.contains("Claude Code is removed, but"), "{told}");
    assert!(told.contains("own sign-out failed"), "{told}");
    d.until("the removal", |v| v.accounts.is_empty().then_some(()))
        .await;
    let log = d
        .core
        .store()
        .read(|conn| aitvaras_store::activity::range(conn, 1, 100))
        .unwrap();
    let entry = log
        .iter()
        .rfind(|e| e.tool == "agent.accounts")
        .expect("logged");
    let detail = entry.detail.clone().unwrap_or_default();
    assert!(detail.contains("couldn't be signed out"), "{detail}");

    // Set up again, it is a new account: nothing of the old one.
    d.core
        .add_agent(ChatAgent::ClaudeCode, "", None)
        .await
        .unwrap();
    let again = d
        .until("the new agent", |v| v.accounts.first().cloned())
        .await;
    assert!(again.id.starts_with("claude@"));
    assert_ne!(again.state, SignInState::SignedIn, "a new account");
}

/// Where Aitvaras keeps the CLI homes belongs to someone else, as in the
/// container image: nothing new can be made there (#452).
fn lock_homes(home: &Path, locked: bool) {
    let dir = home.join(".aitvaras");
    let mode = if locked { 0o555 } else { 0o755 };
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_whose_folder_cant_be_made_isnt_added() {
    let d = device(&["codex"]).await;
    std::fs::create_dir_all(d.home.join(".aitvaras/codex")).unwrap();
    lock_homes(&d.home, true);
    d.core.add_agent(ChatAgent::Codex, "", None).await.unwrap();
    let refused = d.core.add_agent(ChatAgent::Codex, "Work", None).await;
    let refused = refused.unwrap_err().to_string();
    let folder = d.home.join(".aitvaras/accounts/codex-");
    assert!(refused.contains(folder.to_str().unwrap()), "{refused}");
    assert!(refused.contains("Permission denied"), "{refused}");
    let there = d.core.check_accounts(Duration::from_secs(20)).await;
    let there: Vec<_> = there.unwrap().into_iter().map(|a| a.id).collect();
    assert_eq!(there, ["codex"], "the failed one isn't kept");

    // Its name is free again once the folder can be made.
    lock_homes(&d.home, false);
    d.core
        .add_agent(ChatAgent::Codex, "Work", None)
        .await
        .unwrap();
}

/// One added before that was checked: it can be told apart from one still
/// being checked, says what is wrong, and goes away without an error.
#[tokio::test(flavor = "multi_thread")]
async fn an_account_without_its_folder_says_why_and_can_be_removed() {
    let d = device(&["codex"]).await;
    d.core.add_agent(ChatAgent::Codex, "", None).await.unwrap();
    d.core
        .add_agent(ChatAgent::Codex, "Work", None)
        .await
        .unwrap();
    let work = d
        .until("the account", |v| {
            let work = v.accounts.iter().find(|a| a.name == "Work")?;
            (work.state == SignInState::SignedOut).then(|| work.id.clone())
        })
        .await;
    std::fs::remove_dir_all(d.home.join(".aitvaras/accounts")).unwrap();
    lock_homes(&d.home, true);
    let there = d.core.check_accounts(Duration::from_secs(20)).await;
    let there = there.unwrap();
    let state = there.iter().find(|a| a.id == work).unwrap().state;
    assert_eq!(state, SignInState::SignedOut);

    let _ = d
        .core
        .start_login(SignInCli::Codex, Some(work.clone()))
        .await;
    let why = d
        .until("the reason", |v| {
            v.logins
                .iter()
                .find(|l| l.stage == LoginStage::Failed)?
                .message
                .clone()
        })
        .await;
    assert!(why.contains("can't be used: Permission denied"), "{why}");
    d.core.remove_agent(&work, None).await.unwrap();
    lock_homes(&d.home, false);
}

/// An open sign-in ends with its account: it could sign a removed account
/// in again.
#[tokio::test(flavor = "multi_thread")]
async fn removing_an_account_ends_its_open_sign_in() {
    let d = device(&["claude"]).await;
    std::fs::write(
        d.home.join("bin/claude"),
        FAKE_CLI.replace(
            r#"    touch "$home/signed-in" ;;"#,
            r#"    sleep 1; touch "$home/signed-in" ;;"#,
        ),
    )
    .unwrap();
    d.core
        .add_agent(ChatAgent::ClaudeCode, "", None)
        .await
        .unwrap();
    d.core
        .add_agent(ChatAgent::ClaudeCode, "Work", None)
        .await
        .unwrap();
    let work = d
        .until("the account", |v| {
            v.accounts.iter().find(|a| a.name == "Work").cloned()
        })
        .await;
    let login = d
        .core
        .start_login(SignInCli::ClaudeCode, Some(work.id.clone()))
        .await
        .unwrap();
    d.until("its link", |v| {
        v.logins
            .iter()
            .find(|l| l.id == login && l.stage == LoginStage::Waiting)
            .map(|_| ())
    })
    .await;
    d.core.remove_agent(&work.id, None).await.unwrap();
    d.until("its end", |v| {
        v.logins
            .iter()
            .find(|l| l.id == login && l.stage == LoginStage::Cancelled)
            .map(|_| ())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let own = d
        .home
        .join(".aitvaras/accounts")
        .join(work.id.replace('@', "-"));
    assert!(!own.join("signed-in").exists(), "it signed in anyway");
}

/// A CLI whose sign-in shows its link and then waits for the user.
fn waiting_cli(home: &Path) {
    std::fs::write(
        home.join("bin/claude"),
        FAKE_CLI.replace(r#"    touch "$home/signed-in" ;;"#, r#"    sleep 30 ;;"#),
    )
    .unwrap();
}

impl Device {
    /// Starts a sign-in and waits until its link shows.
    async fn open_sign_in(&self) -> String {
        self.core
            .add_agent(ChatAgent::ClaudeCode, "", None)
            .await
            .unwrap();
        let account = self
            .until("the account", |v| v.accounts.first().cloned())
            .await;
        let login = self
            .core
            .start_login(SignInCli::ClaudeCode, Some(account.id))
            .await
            .unwrap();
        self.until("its link", |v| {
            v.logins
                .iter()
                .find(|l| l.id == login && l.stage == LoginStage::Waiting)
                .map(|_| ())
        })
        .await;
        login
    }
}

/// An open sign-in counts as work (#408): an update that waits for an idle
/// device doesn't restart it in the middle. Once it ended, the device is
/// idle again.
#[tokio::test(flavor = "multi_thread")]
async fn an_open_sign_in_keeps_the_device_from_being_idle() {
    let d = device(&["claude"]).await;
    waiting_cli(&d.home);
    assert!(d.core.idle().unwrap(), "nothing works yet");

    let login = d.open_sign_in().await;
    assert!(!d.core.idle().unwrap(), "a sign-in is open");

    d.core.cancel_login(&login).await.unwrap();
    d.until("its end", |v| {
        v.logins
            .iter()
            .find(|l| l.id == login && l.stage == LoginStage::Cancelled)
            .map(|_| ())
    })
    .await;
    assert!(d.core.idle().unwrap(), "the sign-in ended");
}

/// A sign-in nobody finishes holds an update back only for its window.
#[tokio::test(flavor = "multi_thread")]
async fn an_abandoned_sign_in_counts_only_for_its_window() {
    let window = Duration::from_millis(1500);
    let d = device_with_window(&["claude"], Some(window)).await;
    waiting_cli(&d.home);
    let started = std::time::Instant::now();
    d.open_sign_in().await;
    if started.elapsed() < window {
        assert!(!d.core.idle().unwrap(), "inside its window");
    }

    // Nobody answers. Idle again once the window is over, not earlier.
    let deadline = started + Duration::from_secs(20);
    while !d.core.idle().unwrap() {
        assert!(std::time::Instant::now() < deadline, "still not idle");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(started.elapsed() >= window, "idle before the window ended");
}

/// New chats start on an agent that is set up here.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_chat_starts_on_an_agent_that_is_set_up() {
    let d = device(&["claude", "codex"]).await;
    let general = ProjectId::GENERAL.to_string();
    d.core.add_agent(ChatAgent::Codex, "", None).await.unwrap();
    let defaults = d.core.new_chat_defaults(&general).await.unwrap();
    assert_eq!((defaults.agent.as_str(), defaults.account), ("codex", None));
    d.core.remove_agent("codex", None).await.unwrap();
    d.core
        .add_agent(ChatAgent::Codex, "Work", None)
        .await
        .unwrap();
    let defaults = d.core.new_chat_defaults(&general).await.unwrap();
    assert_eq!(defaults.agent, "codex");
    assert!(defaults.account.unwrap().starts_with("codex@"));
}

/// An account that only another device has: chats here go on with this
/// device's one, and the other device's next chat still finds it.
#[tokio::test(flavor = "multi_thread")]
async fn an_account_of_another_device_stays_the_last_choice() {
    let d = device(&["claude", "codex"]).await;
    let general = ProjectId::GENERAL.to_string();
    for agent in [ChatAgent::Codex, ChatAgent::ClaudeCode] {
        d.core.add_agent(agent, "", None).await.unwrap();
    }
    d.core
        .remember_chat_choice(&general, "chats.agent", "claude@far1")
        .await
        .unwrap();
    let defaults = d.core.new_chat_defaults(&general).await.unwrap();
    assert_eq!(
        (defaults.agent.as_str(), defaults.account),
        ("claude", None)
    );
    let used = defaults.elsewhere.unwrap();
    assert_eq!(
        (used.agent.as_str(), used.account.as_deref()),
        ("claude", Some("claude@far1"))
    );
    d.core
        .remember_chat_choice(&general, "chats.agent", "codex")
        .await
        .unwrap();
    let defaults = d.core.new_chat_defaults(&general).await.unwrap();
    assert_eq!(
        (defaults.agent.as_str(), defaults.elsewhere),
        ("codex", None)
    );
}

/// Lists models named after the account, or fails.
#[derive(Debug, Default)]
struct Lists {
    fails: AtomicBool,
}

#[async_trait]
impl Launcher for Lists {
    async fn launch(
        &self,
        _kind: AgentKind,
        _cwd: &Path,
        _start: SessionStart,
        _mode: LaunchMode,
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        Err(LaunchError::Failed("nothing runs here".into()))
    }

    async fn cli_version(&self, _kind: AgentKind) -> Option<String> {
        Some("1.0.0".into())
    }

    async fn models(&self, backend: &Backend) -> Result<Vec<ModelInfo>, LaunchError> {
        if self.fails.load(Ordering::SeqCst) {
            return Err(LaunchError::Failed("the CLI exited".into()));
        }
        let own = backend.account().map_or("first", |_| "second");
        Ok(["a", "b"]
            .iter()
            .map(|name| ModelInfo {
                id: format!("{own}-{name}"),
                aliases: Vec::new(),
                name: format!("{own} {name}"),
                description: String::new(),
                efforts: Vec::new(),
                default_effort: None,
                default: *name == "a",
                more: false,
            })
            .collect())
    }
}

/// An account was removed and another added: what is offered is the new
/// one's list, a list that can't be read says why until Try Again worked,
/// and every offered model can be chosen.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_account_offers_its_own_models_after_another_was_removed() {
    for (agent, kind) in [
        (ChatAgent::Codex, "codex"),
        (ChatAgent::ClaudeCode, "claude"),
    ] {
        let lists = Arc::new(Lists::default());
        let d = device_with(&["claude", "codex"], None, Some(lists.clone())).await;
        let general = ProjectId::GENERAL.to_string();
        d.core.add_agent(agent, "", None).await.unwrap();
        d.until("the first list", |v| {
            (v.accounts.first()?.models.len() == 2).then_some(())
        })
        .await;

        lists.fails.store(true, Ordering::SeqCst);
        d.core.remove_agent(kind, None).await.unwrap();
        assert!(d.core.agent_models(agent).await.unwrap().is_empty());
        let gone = kind.to_owned();
        let left = d
            .core
            .store()
            .read(move |conn| aitvaras_store::agent_models::get(conn, &gone));
        assert_eq!(left.unwrap(), None, "the list went with its account");

        d.core.add_agent(agent, "Work", None).await.unwrap();
        let work = d.until("Work", |v| v.accounts.first().cloned()).await;
        // Signed out is the reason then, and the row says that already.
        d.until("the first check", |v| {
            let account = v.accounts.first()?;
            assert!(account.state != SignInState::SignedOut || account.models_problem.is_none());
            (account.state == SignInState::SignedOut).then_some(())
        })
        .await;
        let own = d
            .home
            .join(".aitvaras/accounts")
            .join(work.id.replace('@', "-"));
        std::fs::write(own.join("signed-in"), "").unwrap();
        d.core
            .check_accounts(Duration::from_secs(20))
            .await
            .unwrap();
        let problem = d
            .until("why there is no list", |v| {
                let account = v.accounts.first()?;
                assert!(account.models.is_empty(), "never the removed one's");
                account.models_problem.clone()
            })
            .await;
        assert_eq!(problem, "Its models couldn't be read: the CLI exited.");
        assert!(d.core.agent_models(agent).await.unwrap().is_empty());

        // A choice from before says what to do.
        let pick = || AgentPick::new(agent, Some(work.id.clone()));
        let refused = d.start(&general, pick(), "first-a").await.unwrap_err();
        assert!(refused.to_string().contains("under Agents"), "{refused}");

        lists.fails.store(false, Ordering::SeqCst);
        d.core.retry_sign_in_check();
        let models = d
            .until("its own list", |v| {
                let account = v.accounts.first()?;
                let read = account.models_problem.is_none() && !account.models.is_empty();
                read.then(|| account.models.clone())
            })
            .await;
        assert_eq!(d.core.agent_models(agent).await.unwrap(), models);
        // New chats go on with the same agent, on a model it has.
        let defaults = d.core.new_chat_defaults(&general).await.unwrap();
        assert!(
            ["", "second-a"].contains(&defaults.model.as_str()),
            "{}",
            defaults.model
        );
        // One bad read goes by itself, also with the CLI's version unchanged.
        let id = work.id.clone();
        d.core
            .store()
            .write(move |ctx| aitvaras_store::agent_models::failed(ctx, &id, "no answer", None))
            .await
            .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let id = work.id.clone();
            let read = d
                .core
                .store()
                .read(move |conn| aitvaras_store::agent_models::get(conn, &id));
            if read.unwrap().unwrap().problem.is_empty() {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "never read again");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        for model in &models {
            assert!(model.id.starts_with("second-"), "{}", model.id);
            d.start(&general, pick(), &model.id).await.unwrap();
        }
    }
}

/// A failed read starts one more, never one after the other, also where the
/// reason names another folder each time.
#[tokio::test(flavor = "multi_thread")]
async fn a_failing_list_is_not_read_in_a_loop() {
    #[derive(Debug, Default)]
    struct Varies(AtomicUsize);
    #[async_trait]
    impl Launcher for Varies {
        async fn launch(
            &self,
            _kind: AgentKind,
            _cwd: &Path,
            _start: SessionStart,
            _mode: LaunchMode,
        ) -> Result<Arc<dyn Agent>, LaunchError> {
            Err(LaunchError::Failed("nothing runs here".into()))
        }
        async fn models(&self, backend: &Backend) -> Result<Vec<ModelInfo>, LaunchError> {
            if backend.kind != AgentKind::Codex {
                return Ok(Vec::new());
            }
            let read = self.0.fetch_add(1, Ordering::SeqCst);
            Err(LaunchError::Failed(format!("no folder at x-{read}")))
        }
    }
    let reads = Arc::new(Varies::default());
    let d = device_with(&["codex"], None, Some(reads.clone())).await;
    d.core.add_agent(ChatAgent::Codex, "", None).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let count = reads.0.load(Ordering::SeqCst);
    assert!((1..8).contains(&count), "{count} reads in a second");

    // Several that fail are read again together, not once for each other.
    for name in ["Two", "Three", "Four"] {
        d.core
            .add_agent(ChatAgent::Codex, name, None)
            .await
            .unwrap();
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    reads.0.store(0, Ordering::SeqCst);
    d.core.retry_sign_in_check();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let count = reads.0.load(Ordering::SeqCst);
    assert!((4..=12).contains(&count), "{count} reads of 4 accounts");
}

/// Two local models, the first one the default now.
#[derive(Debug)]
struct Local;

#[async_trait]
impl LocalModels for Local {
    async fn list(&self) -> Vec<ModelInfo> {
        ["one", "two"]
            .map(|name| ModelInfo {
                id: format!("server/{name}"),
                aliases: Vec::new(),
                name: name.into(),
                description: String::new(),
                efforts: Vec::new(),
                default_effort: None,
                default: name == "one",
                more: false,
            })
            .into()
    }
    async fn offer(&self, model: &str) -> Offer {
        match model {
            "server/one" | "server/two" => Offer::Here,
            _ => Offer::Gone("It's gone.".into()),
        }
    }
    async fn access(&self, _: &str) -> Result<(ModelAccess, aitvaras_agents::LaunchModel), String> {
        Err("nothing runs here".into())
    }
    async fn counts_as_local(&self, _: &str) -> Option<bool> {
        Some(true)
    }
}

#[derive(Debug)]
struct RunsLocal;

#[async_trait]
impl Launcher for RunsLocal {
    async fn launch(
        &self,
        _kind: AgentKind,
        _cwd: &Path,
        _start: SessionStart,
        _mode: LaunchMode,
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        Err(LaunchError::Failed("nothing runs here".into()))
    }
    fn local_models(&self) -> Option<Arc<dyn LocalModels>> {
        Some(Arc::new(Local))
    }
}

/// A local model that is the default now is remembered as itself: it never
/// becomes whichever one is the default later.
#[tokio::test(flavor = "multi_thread")]
async fn a_chosen_local_model_stays_that_one() {
    let d = device_with(&[], None, Some(Arc::new(RunsLocal))).await;
    let general = ProjectId::GENERAL.to_string();
    for (setting, value) in [("chats.agent", "pi"), ("chats.model", "server/one")] {
        d.core
            .remember_chat_choice(&general, setting, value)
            .await
            .unwrap();
    }
    let defaults = d.core.new_chat_defaults(&general).await.unwrap();
    assert_eq!(
        (defaults.agent, defaults.model),
        ("pi".into(), "server/one".into())
    );
}

/// The default's account was removed: new chats go on with that agent's other
/// account, not with another agent set up before it, and without the model
/// only the removed one had.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_chat_stays_with_its_agent_when_the_account_is_gone() {
    let d = device_with(&["claude", "codex"], None, Some(Arc::new(Lists::default()))).await;
    let general = ProjectId::GENERAL.to_string();
    d.core
        .add_agent(ChatAgent::ClaudeCode, "", None)
        .await
        .unwrap();
    d.core.add_agent(ChatAgent::Codex, "", None).await.unwrap();
    d.until("the lists", |v| {
        (v.accounts.len() == 2 && v.accounts.iter().all(|a| !a.models.is_empty())).then_some(())
    })
    .await;
    for (setting, value) in [("chats.agent", "codex"), ("chats.model", "first-b")] {
        d.core
            .remember_chat_choice(&general, setting, value)
            .await
            .unwrap();
    }
    let defaults = d.core.new_chat_defaults(&general).await.unwrap();
    assert_eq!(
        (defaults.agent, defaults.model),
        ("codex".into(), "first-b".into())
    );

    d.core
        .add_agent(ChatAgent::Codex, "Work", None)
        .await
        .unwrap();
    d.core.remove_agent("codex", None).await.unwrap();
    let defaults = d.core.new_chat_defaults(&general).await.unwrap();
    assert_eq!(defaults.agent, "codex");
    assert!(defaults.account.unwrap().starts_with("codex@"));
    assert_eq!(defaults.model, "", "the other account may not have it");

    let set = async |agent: &str, model: &str| {
        for (setting, value) in [("chats.agent", agent), ("chats.model", model)] {
            let value = format!("\"{value}\"");
            d.core
                .set_setting(setting, None, Some(&value), None)
                .await
                .unwrap();
        }
    };
    // The setting's model goes with the setting's agent, not with this one.
    set("claude", "first-a").await;
    let defaults = d.core.new_chat_defaults(&general).await.unwrap();
    assert_eq!(
        (defaults.agent.as_str(), defaults.model.as_str()),
        ("codex", "")
    );
    // Where nothing was chosen in the project, the setting's agent goes on
    // with its other account, on a model that one has.
    set("codex", "first-b").await;
    let project = d.core.create_project("Example").await.unwrap().id;
    let defaults = d.core.new_chat_defaults(&project).await.unwrap();
    assert_eq!(
        (defaults.agent.as_str(), defaults.model.as_str()),
        ("codex", "")
    );
}

/// Some CLIs also list models while signed out; signing in reads them again.
#[tokio::test(flavor = "multi_thread")]
async fn a_list_from_before_the_sign_in_is_read_again() {
    #[derive(Debug, Default)]
    struct Plan(AtomicBool);
    #[async_trait]
    impl Launcher for Plan {
        async fn launch(
            &self,
            _kind: AgentKind,
            _cwd: &Path,
            _start: SessionStart,
            _mode: LaunchMode,
        ) -> Result<Arc<dyn Agent>, LaunchError> {
            Err(LaunchError::Failed("nothing runs here".into()))
        }
        async fn cli_version(&self, _kind: AgentKind) -> Option<String> {
            Some("1.0.0".into())
        }
        async fn models(&self, backend: &Backend) -> Result<Vec<ModelInfo>, LaunchError> {
            let mut models = Lists::default().models(backend).await?;
            if !self.0.load(Ordering::SeqCst) {
                models.truncate(1);
            }
            Ok(models)
        }
    }
    let plan = Arc::new(Plan::default());
    let d = device_with(&["claude"], None, Some(plan.clone())).await;
    std::fs::create_dir_all(d.home.join(".aitvaras/claude")).unwrap();
    d.core
        .add_agent(ChatAgent::ClaudeCode, "Work", None)
        .await
        .unwrap();
    let work = d
        .until("the first list", |v| {
            let account = v.accounts.first()?;
            (account.models.len() == 1).then(|| account.clone())
        })
        .await;
    plan.0.store(true, Ordering::SeqCst);
    d.core
        .start_login(SignInCli::ClaudeCode, Some(work.id))
        .await
        .unwrap();
    d.until("the list after the sign-in", |v| {
        (v.accounts.first()?.models.len() == 2).then_some(())
    })
    .await;
}

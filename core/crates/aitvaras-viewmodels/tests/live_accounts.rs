//! The live check of #344: two real accounts of one CLI, side by side. Each
//! has its own sign-in, runs a chat of its own on the cheapest model, a chat
//! switches from one to the other and keeps its context, and removing one
//! signs only that one out.
//!
//! It needs two accounts at the provider and a person for the browser, so
//! it's ignored by default. The steps are in docs/TESTING.md, "Two accounts
//! of one CLI".
//!
//! The accounts live in a folder of their own (`~/.aitvaras/accounts/live`).
//! The CLI's first account, which is the
//! device's real sign-in, is out of reach: [`OwnOnly`] never runs a CLI for
//! it, and neither does [`OwnChats`].
#![allow(clippy::unwrap_used, clippy::print_stdout)]

mod live_common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::login::{LoginCli, LoginCommand};
use aitvaras_agents::{Agent, AgentKind, ModelInfo, SessionStart, launch};
use aitvaras_chat::{
    Backend, ChatLaunch, CliLauncher, LaunchError, LaunchMode, Launched, Launcher,
};
use aitvaras_model::NoNotifier;
use aitvaras_store::{accounts, agent_models};
use aitvaras_testkit::record::{CLAUDE_MODEL, CODEX_MODEL};
use aitvaras_viewmodels::logins::{InstalledLogins, LoginRunner, SignOut};
use aitvaras_viewmodels::{
    AgentPick, AgentSource, AgentsListener, AgentsView, ChatAgent, ChatMode, Checked, Core,
    CoreConfig, LoginStage, SignInCli, SignInState,
};
use async_trait::async_trait;
use live_common::{TURN, until};

/// The two test accounts' ids after `<cli>@`, the same in every run.
const OWN: [&str; 2] = ["livea", "liveb"];

/// Signs in, checks and signs out only the test's two accounts.
#[derive(Debug)]
struct OwnOnly(InstalledLogins);

fn ours(account: Option<&str>) -> bool {
    account.is_some_and(|account| OWN.contains(&account))
}

#[async_trait]
impl LoginRunner for OwnOnly {
    fn installed(&self, cli: LoginCli) -> bool {
        self.0.installed(cli)
    }
    fn command(
        &self,
        cli: LoginCli,
        account: Option<&str>,
        scratch: PathBuf,
    ) -> Result<LoginCommand, String> {
        if !ours(account) {
            return Err("only the test's accounts".to_owned());
        }
        self.0.command(cli, account, scratch)
    }
    async fn check(&self, cli: LoginCli, account: Option<&str>) -> Checked {
        if ours(account) {
            self.0.check(cli, account).await
        } else {
            SignInState::Unknown.into()
        }
    }
    async fn sign_out(&self, cli: LoginCli, account: Option<&str>) -> SignOut {
        if !ours(account) {
            return SignOut::Kept;
        }
        self.0.sign_out(cli, account).await
    }
}

/// Starts chats only on the test's two accounts.
#[derive(Debug)]
struct OwnChats(CliLauncher);

#[async_trait]
impl Launcher for OwnChats {
    async fn launch(
        &self,
        _kind: AgentKind,
        _cwd: &Path,
        _start: SessionStart,
        _mode: LaunchMode,
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        Err(LaunchError::Failed("only the test's accounts".into()))
    }
    async fn launch_chat(
        &self,
        kind: AgentKind,
        cwd: &Path,
        start: SessionStart,
        mode: LaunchMode,
        chat: &ChatLaunch,
    ) -> Result<Launched, LaunchError> {
        if !ours(chat.account.as_deref()) {
            return Err(LaunchError::Failed("only the test's accounts".into()));
        }
        self.0.launch_chat(kind, cwd, start, mode, chat).await
    }
    async fn models(&self, backend: &Backend) -> Result<Vec<ModelInfo>, LaunchError> {
        if !ours(backend.account()) {
            return Err(LaunchError::Failed("only the test's accounts".into()));
        }
        self.0.models(backend).await
    }
}

/// Where the two accounts' folders are below: inside the folder of the real
/// accounts, which no agent may read, under a name no real one has.
fn root_in(home: &Path) -> PathBuf {
    home.join(launch::ACCOUNTS_DIR).join("live")
}

fn root() -> PathBuf {
    let root = root_in(Path::new(&std::env::var_os("HOME").unwrap()));
    launch::ensure_account_home(&root).unwrap();
    root
}

struct Agents(tokio::sync::watch::Sender<AgentsView>);

impl AgentsListener for Agents {
    fn on_agents(&self, agents: AgentsView) {
        self.0.send_replace(agents);
    }
}

struct Live {
    core: Arc<Core>,
    root: PathBuf,
    agent: ChatAgent,
    kind: AgentKind,
    name: &'static str,
    model: String,
    dir: tempfile::TempDir,
}

impl Live {
    async fn open(agent: ChatAgent) -> Live {
        let (kind, name, wanted) = match agent {
            ChatAgent::ClaudeCode => (AgentKind::Claude, "claude", CLAUDE_MODEL),
            ChatAgent::Codex => (AgentKind::Codex, "codex", CODEX_MODEL),
            ChatAgent::Pi => unreachable!("Pi has no accounts"),
        };
        let root = root();
        let dir = tempfile::tempdir().unwrap();
        let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
        config.home = Some(dir.path().join("home"));
        config.logins = Some(Arc::new(OwnOnly(InstalledLogins::with_env(
            std::env::vars().collect(),
            Some(root.clone()),
        ))));
        config.agents = AgentSource::Custom {
            launcher: Arc::new(OwnChats(
                CliLauncher::from_environment().with_accounts_below(root.clone()),
            )),
            input_ids: Arc::new(aitvaras_model::RandomIds),
        };
        let core = Core::open(config, Arc::new(NoNotifier)).await.unwrap();
        // The first account an agent gets is the device's own; it is taken
        // out of use here without a sign-out.
        core.store()
            .write(move |ctx| {
                accounts::add(ctx, name, "Not used", "unused")?;
                accounts::remove(ctx, name)?;
                for own in OWN {
                    accounts::add(ctx, name, own, own)?;
                }
                Ok(())
            })
            .await
            .unwrap();
        Live {
            core,
            root,
            agent,
            kind,
            name,
            model: wanted.to_owned(),
            dir,
        }
    }

    fn id(&self, own: &str) -> String {
        format!("{}@{own}", self.name)
    }

    fn pick(&self, own: &str) -> AgentPick {
        AgentPick::new(self.agent, Some(self.id(own)))
    }

    async fn state(&self, own: &str) -> Option<SignInState> {
        let rows = self
            .core
            .check_accounts(Duration::from_secs(60))
            .await
            .unwrap();
        rows.into_iter()
            .find(|row| row.id == self.id(own))
            .map(|row| row.state)
    }

    /// Shows the provider's page and waits until the user has signed in.
    async fn sign_in(&self, own: &str) {
        let (sender, mut views) = tokio::sync::watch::channel(AgentsView::default());
        let _screen = self.core.subscribe_agents(Arc::new(Agents(sender)));
        let cli = match self.agent {
            ChatAgent::ClaudeCode => SignInCli::ClaudeCode,
            ChatAgent::Codex => SignInCli::Codex,
            ChatAgent::Pi => unreachable!("Pi has no accounts"),
        };
        let login = self
            .core
            .start_login(cli, Some(self.id(own)))
            .await
            .unwrap();
        let mut shown = false;
        loop {
            let row = views
                .borrow_and_update()
                .logins
                .iter()
                .find(|row| row.id == login)
                .cloned();
            if let Some(row) = row {
                match row.stage {
                    LoginStage::SignedIn => return,
                    // Claude Code's link comes after its page for pasting a code.
                    LoginStage::Waiting if !shown && row.link.is_some() => {
                        shown = true;
                        println!(
                            "\nSign in account {own}, in a browser window of its own:\n{}",
                            row.link.unwrap_or_default()
                        );
                        if let Some(code) = row.device_code {
                            println!("Code: {code}");
                        }
                    }
                    LoginStage::Failed | LoginStage::Expired | LoginStage::Cancelled => {
                        panic!("{own} wasn't signed in: {:?}", row.message)
                    }
                    _ => {}
                }
            }
            views.changed().await.unwrap();
        }
    }

    /// The cheapest model as this account's CLI names it.
    async fn read_models(&mut self, own: &str) {
        let backend = Backend::parse(&self.id(own)).unwrap();
        let launcher = CliLauncher::from_environment().with_accounts_below(self.root.clone());
        let models = launcher.models(&backend).await.unwrap();
        let wanted = match self.agent {
            ChatAgent::ClaudeCode => CLAUDE_MODEL,
            ChatAgent::Codex => CODEX_MODEL,
            ChatAgent::Pi => unreachable!("Pi has no accounts"),
        };
        self.model = models
            .iter()
            .find(|model| {
                model.id == wanted
                    || model.id.contains(wanted)
                    || model.aliases.iter().any(|alias| alias == wanted)
            })
            .unwrap_or_else(|| panic!("{own} doesn't offer {wanted}"))
            .id
            .clone();
        let (id, models) = (self.id(own), serde_json::to_string(&models).unwrap());
        self.core
            .store()
            .write(move |ctx| agent_models::save(ctx, &id, "live", &models))
            .await
            .unwrap();
    }

    /// Whether the account's own folder holds a session with `word`.
    fn holds(&self, own: &str, word: &str) -> bool {
        fn search(dir: &Path, word: &[u8]) -> bool {
            std::fs::read_dir(dir).is_ok_and(|entries| {
                entries.flatten().any(|entry| {
                    let path = entry.path();
                    if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                        return search(&path, word);
                    }
                    path.extension().is_some_and(|end| end == "jsonl")
                        && std::fs::read(&path)
                            .is_ok_and(|text| text.windows(word.len()).any(|part| part == word))
                })
            })
        }
        let home = launch::account_home(&self.root, self.kind, own).unwrap();
        search(&home, word.as_bytes())
    }

    async fn answered(&self, chat: &str) -> String {
        let id: aitvaras_model::ChatId = chat.parse().unwrap();
        let store = self.core.store();
        until("the turn ends", TURN, || {
            let status = store
                .read(|conn| aitvaras_store::chats::get(conn, id))
                .unwrap()
                .unwrap()
                .status;
            assert_ne!(status, aitvaras_store::chats::ChatStatus::Failed);
            status == aitvaras_store::chats::ChatStatus::Idle
        })
        .await;
        store
            .read(|conn| aitvaras_store::chats::range(conn, id, 0, u64::MAX >> 1))
            .unwrap()
            .iter()
            .rev()
            .filter_map(|row| serde_json::from_str::<serde_json::Value>(&row.json).ok())
            .find(|row| row["row"] == "assistant" && row["commentary"] != true)
            .and_then(|row| row["text"].as_str().map(str::to_lowercase))
            .unwrap_or_default()
    }
}

/// `livea` stays signed in between runs, so other agents must not get at it.
#[test]
fn no_other_agent_reads_the_live_accounts() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let own = |own| launch::account_home(&root_in(&home), AgentKind::Codex, own).unwrap();
    let project = home.join("project");
    for dir in [&own("livea"), &own("liveb"), &project] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let host = aitvaras_agents::sandbox::Host {
        home: Some(home.clone()),
        ..Default::default()
    };
    let denied = |profile: launch::Profile, path: &Path| {
        let spec = launch::LaunchSpec::new(&project, profile);
        aitvaras_agents::sandbox::for_launch(AgentKind::Codex, &spec, &host)
            .unwrap()
            .policy
            .is_read_denied(path)
    };
    let login = |name| own(name).join("auth.json");
    assert!(denied(
        launch::Profile::default_home("default"),
        &login("livea")
    ));
    let second = launch::Profile {
        home: Some(own("liveb")),
        ..launch::Profile::default_home("liveb")
    };
    assert!(denied(second, &login("livea")));
}

async fn two_accounts(agent: ChatAgent) {
    let [a, b] = OWN;
    let mut live = Live::open(agent).await;
    for own in OWN {
        if live.state(own).await != Some(SignInState::SignedIn) {
            live.sign_in(own).await;
        }
        assert_eq!(live.state(own).await, Some(SignInState::SignedIn), "{own}");
        live.read_models(own).await;
    }

    let project = live.core.create_project("Live").await.unwrap().id;
    let folder = live.dir.path().join("live");
    std::fs::create_dir_all(&folder).unwrap();
    live.core
        .set_project_folder(&project, Some(folder.to_string_lossy().into()))
        .await
        .unwrap();

    // One chat on each, at the same time, each in its account's folder. The
    // words are new in every run: the folders keep old sessions.
    let run = std::process::id();
    let words = [format!("kumquat{run}"), format!("lychee{run}")];
    let mut chats = Vec::new();
    for (own, word) in OWN.iter().zip(&words) {
        let text = format!("Remember this code word for later: {word}. Reply with just OK.");
        chats.push(
            live.core
                .start_chat_with(
                    &project,
                    live.pick(own),
                    &text,
                    Some(ChatMode::Ask),
                    false,
                    &[],
                    Some(live.model.clone()),
                    None,
                )
                .await
                .unwrap(),
        );
    }
    for chat in &chats {
        live.answered(chat).await;
    }
    for (own, word) in OWN.iter().zip(&words) {
        for other in OWN {
            assert_eq!(live.holds(other, word), other == *own, "{word} in {other}");
        }
    }

    // The first chat goes on with the other account and keeps its context.
    live.core
        .set_chat_agent(&chats[0], live.pick(b), &live.model, "")
        .await
        .unwrap();
    live.core
        .send_message(&chats[0], "What was the code word? Reply with only it.")
        .await
        .unwrap();
    let answer = live.answered(&chats[0]).await;
    println!("After the switch: {answer}");
    assert!(answer.contains(&words[0]), "{answer}");
    assert!(live.holds(b, &words[0]), "it ran on the other account");

    // Removing one signs only that one out.
    live.core.remove_agent(&live.id(b), None).await.unwrap();
    assert_eq!(live.state(b).await, None);
    assert_eq!(live.state(a).await, Some(SignInState::SignedIn));
    let cli = match agent {
        ChatAgent::ClaudeCode => LoginCli::ClaudeCode,
        ChatAgent::Codex => LoginCli::Codex,
        ChatAgent::Pi => unreachable!("Pi has no accounts"),
    };
    let runner = InstalledLogins::with_env(std::env::vars().collect(), Some(live.root.clone()));
    assert_eq!(
        runner.check(cli, Some(b)).await.state,
        SignInState::SignedOut
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs two Claude accounts and a person for the browser"]
async fn two_claude_accounts_side_by_side() {
    two_accounts(ChatAgent::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs two Codex accounts and a person for the browser"]
async fn two_codex_accounts_side_by_side() {
    two_accounts(ChatAgent::Codex).await;
}

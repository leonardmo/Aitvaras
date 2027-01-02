//! Test harness: a store, the policy engine and the chat service, with
//! agents from recorded CLI sessions or a scripted fake.

// Each test binary uses part of the harness.
#![allow(dead_code, unused_imports, clippy::unwrap_used)]

use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_agents::claude::ClaudeAdapter;
use aitvaras_agents::codex::CodexAdapter;
use aitvaras_agents::launch::{LaunchSpec, Profile};
use aitvaras_agents::pi::PiAdapter;
use aitvaras_agents::transcript::Row;
use aitvaras_agents::{Agent, AgentKind, InputId, PermissionPolicy, SessionStart};
use aitvaras_chat::{ChatService, LaunchError, Launcher};
use aitvaras_model::{ApprovalCard, ChatId, IdSource};
use aitvaras_policy::{Engine, ToolRegistry};
use aitvaras_store::chats::{self, ChatRecord};
use aitvaras_store::{Store, StoreConfig, activity, approvals};
pub use aitvaras_testkit::FakeAgent;
use aitvaras_testkit::record::CODEX_MODEL;
use aitvaras_testkit::replay::Process;
use aitvaras_testkit::scenario::{self, PROJECT, Step};
use aitvaras_testkit::{End, Fixture, ManualClock, RecordingNotifier, Replay, SequentialIds};
use async_trait::async_trait;

/// Input IDs as the recordings expect them: 1, 2, 3, …
#[derive(Debug, Default)]
pub struct InputIds(AtomicU8);

impl IdSource for InputIds {
    fn new_uuid(&self) -> uuid::Uuid {
        scenario::input_id(self.0.fetch_add(1, Ordering::Relaxed) + 1).0
    }
}

pub struct Setup {
    pub service: Arc<ChatService>,
    pub store: Store,
    pub engine: Arc<Engine>,
    pub ids: Arc<SequentialIds>,
    /// Numbers messages across restarts, as the recordings do.
    pub inputs: Arc<InputIds>,
    pub dir: tempfile::TempDir,
    pub clock: Arc<ManualClock>,
    /// What the policy and the chats posted.
    pub notifier: Arc<RecordingNotifier>,
}

pub fn open_store(dir: &Path, ids: Arc<SequentialIds>) -> Store {
    open_store_at(dir, ids, ManualClock::new())
}

pub fn open_store_at(dir: &Path, ids: Arc<SequentialIds>, clock: Arc<ManualClock>) -> Store {
    Store::open(StoreConfig {
        path: dir.join("core.sqlite"),
        clock,
        ids,
        readers: 2,
    })
    .unwrap()
}

pub async fn setup(launcher: Arc<dyn Launcher>) -> Setup {
    aitvaras_sandbox::set_test_helper(std::path::Path::new(env!(
        "CARGO_BIN_EXE_aitvaras-chat-sandbox-helper"
    )));
    let dir = tempfile::tempdir().unwrap();
    let ids = SequentialIds::new();
    let clock = ManualClock::new();
    let store = open_store_at(dir.path(), ids.clone(), clock.clone());
    reopen_at(
        store,
        ids,
        Arc::new(InputIds::default()),
        dir,
        launcher,
        clock,
    )
    .await
}

/// A service on an existing store, as after an app restart.
pub async fn reopen(
    store: Store,
    ids: Arc<SequentialIds>,
    inputs: Arc<InputIds>,
    dir: tempfile::TempDir,
    launcher: Arc<dyn Launcher>,
) -> Setup {
    reopen_at(store, ids, inputs, dir, launcher, ManualClock::new()).await
}

async fn reopen_at(
    store: Store,
    ids: Arc<SequentialIds>,
    inputs: Arc<InputIds>,
    dir: tempfile::TempDir,
    launcher: Arc<dyn Launcher>,
    clock: Arc<ManualClock>,
) -> Setup {
    let notifier = RecordingNotifier::new();
    let engine = Engine::new(store.clone(), ToolRegistry::new(), notifier.clone());
    engine.recover().await.unwrap();
    let service = ChatService::new(
        store.clone(),
        engine.clone(),
        launcher,
        dir.path().join("workspace"),
        inputs.clone(),
    );
    service.set_attachments(dir.path().join("attachments"), Default::default());
    service.recover().await.unwrap();
    Setup {
        service,
        store,
        engine,
        ids,
        inputs,
        dir,
        clock,
        notifier,
    }
}

impl Setup {
    /// The app quits (agents end, turns are left as they are) and starts
    /// again on the same database, at the same time.
    pub async fn restart(self, launcher: Arc<dyn Launcher>) -> Setup {
        self.service.shutdown().await;
        let Setup {
            store,
            ids,
            inputs,
            dir,
            clock,
            ..
        } = self;
        reopen_at(store, ids, inputs, dir, launcher, clock).await
    }

    pub fn chat(&self, id: ChatId) -> ChatRecord {
        self.store.read(|c| chats::get(c, id)).unwrap().unwrap()
    }

    pub fn rows(&self, id: ChatId) -> Vec<Row> {
        self.store
            .read(|c| chats::range(c, id, 1, u64::MAX >> 2))
            .unwrap()
            .into_iter()
            .map(|r| serde_json::from_str(&r.json).unwrap())
            .collect()
    }

    pub fn queue(&self, id: ChatId) -> Vec<aitvaras_store::turns::Queued> {
        self.store
            .read(|c| aitvaras_store::turns::queue(c, id))
            .unwrap()
    }

    /// The activity log, without the names Aitvaras gave chats: that
    /// happens beside the turn, in every test whose agent didn't.
    pub fn entries(&self) -> Vec<aitvaras_model::ActivityEntry> {
        let mut entries = self.all_entries();
        entries.retain(|entry| entry.tool != "chat.name");
        entries
    }

    pub fn all_entries(&self) -> Vec<aitvaras_model::ActivityEntry> {
        self.store
            .read(|c| activity::range(c, 1, u64::MAX >> 2))
            .unwrap()
    }

    /// Re-checks `f` after every store change until it returns something.
    pub async fn wait_until<T>(&self, what: &str, f: impl Fn(&Self) -> Option<T>) -> T {
        let mut changes = self.store.subscribe();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(value) = f(self) {
                return value;
            }
            let now = tokio::time::Instant::now();
            assert!(now < deadline, "timed out waiting for {what}");
            // What a fake agent got changes nothing in the store.
            let _ = tokio::time::timeout(Duration::from_millis(50), changes.recv()).await;
        }
    }

    pub async fn pending_card(&self) -> ApprovalCard {
        self.wait_until("an approval card", |s| {
            s.store.read(approvals::pending).unwrap().pop()
        })
        .await
    }

    /// Waits for the turn to end, answering every card with `answer`
    /// (`None` allows once, `Some(reason)` denies).
    pub async fn finish_turn(&self, chat: ChatId, answer: Option<&str>) -> ChatRecord {
        loop {
            let next = self
                .wait_until("the turn to end or a card", |s| {
                    if let Some(card) = s.store.read(approvals::pending).unwrap().pop() {
                        return Some(Err(card));
                    }
                    let record = s.chat(chat);
                    (!record.status.is_active()).then_some(Ok(record))
                })
                .await;
            match next {
                Ok(record) => return record,
                Err(card) => match answer {
                    None => self
                        .engine
                        .approve(card.id, aitvaras_model::ApprovalScope::Once)
                        .await
                        .unwrap(),
                    Some(reason) => self
                        .engine
                        .deny(card.id, Some(reason.into()))
                        .await
                        .unwrap(),
                },
            }
        }
    }
}

/// The text of a scenario's `n`th Send step.
pub fn sent_text(kind: AgentKind, name: &str, n: usize) -> &'static str {
    scenario::find(kind, name)
        .unwrap()
        .steps
        .iter()
        .filter_map(|step| match step {
            Step::Send { text, .. } => Some(*text),
            _ => None,
        })
        .nth(n)
        .unwrap()
}

fn codex_spec(policy: PermissionPolicy) -> LaunchSpec {
    let mut spec = LaunchSpec::new(PROJECT, Profile::default_home("default"));
    spec.policy = policy;
    spec.model = Some(CODEX_MODEL.into());
    spec.effort = Some("low".into());
    spec
}

fn pi_spec(policy: PermissionPolicy) -> LaunchSpec {
    let mut spec = LaunchSpec::new(PROJECT, Profile::default_home("default"));
    spec.policy = policy;
    spec.model_access = Some(aitvaras_testkit::record::pi_access());
    spec
}

/// Plays one recorded session. A restart continues the same recording,
/// like the recorder's own restart step.
#[derive(Debug)]
pub struct ReplayLauncher {
    policy: PermissionPolicy,
    replay: Arc<Replay>,
    pub starts: Mutex<Vec<SessionStart>>,
}

impl ReplayLauncher {
    pub fn new(kind: AgentKind, name: &str) -> Arc<Self> {
        let dir = match kind {
            AgentKind::Claude => "claude",
            AgentKind::Codex => "codex",
            AgentKind::Pi => "pi",
        };
        Self::with_fixture(kind, name, &Fixture::named(dir, name))
    }

    pub fn with_fixture(kind: AgentKind, name: &str, fixture: &Fixture) -> Arc<Self> {
        Arc::new(ReplayLauncher {
            policy: scenario::find(kind, name).unwrap().policy,
            replay: Arc::new(Replay::new(fixture, End::Hang)),
            starts: Mutex::new(Vec::new()),
        })
    }

    /// Frames the service sent that the recording doesn't have.
    pub fn problems(&self) -> Vec<String> {
        self.replay
            .problems()
            .into_iter()
            .filter(|p| !p.contains("never delivered"))
            .collect()
    }
}

#[async_trait]
impl Launcher for ReplayLauncher {
    async fn launch(
        &self,
        kind: AgentKind,
        _cwd: &Path,
        start: SessionStart,
        _mode: aitvaras_chat::LaunchMode,
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        self.starts.lock().unwrap().push(start.clone());
        let transport = Arc::new(Process(self.replay.clone()));
        let agent: Arc<dyn Agent> = match kind {
            AgentKind::Claude => Arc::new(
                ClaudeAdapter::new(transport, PROJECT, None)
                    .with_file_probe(Arc::new(|_| false))
                    .with_policy(self.policy),
            ),
            AgentKind::Codex => Arc::new(CodexAdapter::new(transport, codex_spec(self.policy))),
            AgentKind::Pi => Arc::new(PiAdapter::new(transport, pi_spec(self.policy))),
        };
        agent
            .start(start)
            .await
            .map_err(|error| LaunchError::Failed(error.to_string()))?;
        Ok(agent)
    }
}

/// No CLI installed.
#[derive(Debug)]
pub struct Missing;

#[async_trait]
impl Launcher for Missing {
    async fn launch(
        &self,
        kind: AgentKind,
        _cwd: &Path,
        _start: SessionStart,
        _mode: aitvaras_chat::LaunchMode,
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        Err(LaunchError::NotInstalled(kind))
    }
}

/// What the fake Auto reviewer answers (D33).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Says {
    Allow,
    /// Blocks with this reason, after the reasoned stage.
    #[default]
    Block,
    /// The launcher has no reviewer: Auto falls back to D30's rules.
    NoReviewer,
    /// Answers without a verdict: a block that only fails closed.
    Unclear,
}

/// The reason [`Says::Block`] gives.
pub const BLOCK_REASON: &str = "The user didn't ask for this.";

/// Hands out scripted agents; the test drives their events.
#[derive(Debug, Default)]
pub struct FakeLauncher {
    pub edit_hooks: Mutex<Vec<Arc<dyn aitvaras_agents::claude::EditHook>>>,
    pub agents: Mutex<Vec<Arc<FakeAgent>>>,
    pub starts: Mutex<Vec<SessionStart>>,
    pub modes: Mutex<Vec<aitvaras_chat::LaunchMode>>,
    /// The hosts of its project each chat started with (D31).
    pub hosts: Mutex<Vec<Vec<String>>>,
    /// The folder, hosts and command of each project setup, which runs
    /// without a sandbox here.
    pub setups: Mutex<Vec<(std::path::PathBuf, Vec<String>, String)>>,
    /// The folder each agent started in.
    pub cwds: Mutex<Vec<std::path::PathBuf>>,
    /// What the reviewer answers. Every review run is a fresh fake agent
    /// that answers in the fenced form the reviewer expects.
    pub review: Mutex<Says>,
    /// The prompt each review run got.
    pub prompts: Arc<Mutex<Vec<String>>>,
    /// What a run asked to name a chat answers; empty: nothing usable.
    pub name: Arc<Mutex<String>>,
    /// The prompt each of those runs got.
    pub name_prompts: Arc<Mutex<Vec<String>>>,
    /// The model each review or naming run was asked for.
    pub review_models: Mutex<Vec<String>>,
    /// The agent of every such run and every review.
    pub runs: Arc<Mutex<Vec<Arc<FakeAgent>>>>,
    /// Once set ([`FakeLauncher::hold_reviews`]), each review run waits
    /// for a permit ([`FakeLauncher::release_review`]) before it answers.
    pub held: Arc<Mutex<Option<Arc<tokio::sync::Semaphore>>>>,
    /// The models the fake CLI lists, and its version (#282).
    pub models: Mutex<Vec<aitvaras_agents::ModelInfo>>,
    pub version: Mutex<Option<String>>,
    /// Reading the list fails.
    pub models_fail: std::sync::atomic::AtomicBool,
    /// Holds each read, after what it says is known, until it is told.
    pub models_wait: Mutex<Option<Arc<tokio::sync::Notify>>>,
    /// How often the list was read.
    pub model_reads: std::sync::atomic::AtomicUsize,
    /// The model and effort each chat launch got.
    pub chat_models: Mutex<Vec<(String, String)>>,
    /// Whether each chat launch can propose changes (D16).
    pub proposes: Mutex<Vec<bool>>,
    /// The account each chat launch got (#344).
    pub accounts: Mutex<Vec<Option<String>>>,
    /// The agent each launch started.
    pub kinds: Mutex<Vec<AgentKind>>,
    /// Launching these agents fails as if their CLI weren't installed.
    pub missing: Mutex<Vec<AgentKind>>,
    /// No launch can go on with an earlier session.
    pub no_resume: std::sync::atomic::AtomicBool,
    /// Chats that are gone, as the service said.
    pub forgotten: std::sync::Mutex<Vec<ChatId>>,
    /// Chats it still keeps something for.
    pub kept: std::sync::Mutex<Vec<ChatId>>,
    /// Agents launched from now on never acknowledge a message.
    pub no_ack: std::sync::atomic::AtomicBool,
    /// Pi's models count as local.
    pub counts_local: std::sync::atomic::AtomicBool,
    /// The context a launch has; 0: it doesn't know.
    pub window: std::sync::atomic::AtomicU64,
    /// The program a launch runs now ([`Launcher::runs`]).
    pub program: Mutex<Option<std::path::PathBuf>>,
    /// An agent starts before its model counts as local.
    pub early: std::sync::atomic::AtomicBool,
    /// The local model's server doesn't answer.
    pub silent: std::sync::atomic::AtomicBool,
    /// Where chats on Pi get their models; `None`: from `models`.
    pub local: Mutex<Option<Arc<dyn aitvaras_chat::LocalModels>>>,
    /// Chat launches wait for their model until they are stopped.
    pub loading: std::sync::atomic::AtomicBool,
    /// How many did.
    pub loads: std::sync::atomic::AtomicUsize,
    /// What a run that explains a command answers; `{fence}` is its mark's.
    pub explains: Arc<Mutex<String>>,
    /// The agent, model and effort of each such run, and its prompt.
    pub helpers: Mutex<Vec<(AgentKind, String, String)>>,
    pub helper_prompts: Arc<Mutex<Vec<String>>>,
}

impl FakeLauncher {
    pub fn says(&self, says: Says) {
        *self.review.lock().unwrap() = says;
    }

    pub fn prompts(&self) -> Vec<String> {
        self.prompts.lock().unwrap().clone()
    }

    /// Review runs answer only as [`FakeLauncher::release_review`] lets them.
    pub fn hold_reviews(&self) {
        *self.held.lock().unwrap() = Some(Arc::new(tokio::sync::Semaphore::new(0)));
    }

    /// Lets one held review run answer.
    pub fn release_review(&self) {
        if let Some(held) = self.held.lock().unwrap().as_ref() {
            held.add_permits(1);
        }
    }

    pub fn latest(&self) -> Arc<FakeAgent> {
        self.agents.lock().unwrap().last().cloned().unwrap()
    }

    pub fn launched(&self) -> usize {
        self.agents.lock().unwrap().len()
    }
}

#[async_trait]
impl Launcher for FakeLauncher {
    fn runs(&self, _kind: AgentKind) -> Option<std::path::PathBuf> {
        self.program.lock().unwrap().clone()
    }

    async fn counts_as_local(&self, backend: &aitvaras_chat::Backend, model: &str) -> Option<bool> {
        if self.silent.load(Ordering::SeqCst) {
            return None;
        }
        if backend.kind == AgentKind::Pi
            && let Some(models) = self.local_models()
        {
            return models.counts_as_local(model).await;
        }
        Some(backend.kind == AgentKind::Pi && self.counts_local.load(Ordering::SeqCst))
    }

    async fn setup(
        &self,
        cwd: &Path,
        _project: aitvaras_model::ProjectId,
        hosts: &[String],
        command: &str,
    ) -> Result<aitvaras_agents::ProcessSpec, LaunchError> {
        self.setups
            .lock()
            .unwrap()
            .push((cwd.into(), hosts.to_vec(), command.into()));
        Ok(aitvaras_agents::ProcessSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), command.into()],
            cwd: cwd.into(),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            sandbox: None,
            pi: None,
            model: None,
        })
    }

    async fn launch_chat(
        &self,
        kind: AgentKind,
        cwd: &Path,
        start: SessionStart,
        mode: aitvaras_chat::LaunchMode,
        chat: &aitvaras_chat::ChatLaunch,
    ) -> Result<aitvaras_chat::Launched, LaunchError> {
        if self.loading.load(std::sync::atomic::Ordering::SeqCst) {
            self.loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            chat.stopped.cancelled().await;
            return Err(LaunchError::Failed("It was stopped.".into()));
        }
        if let Some(hook) = &chat.edit_hook {
            self.edit_hooks.lock().unwrap().push(hook.clone());
        }
        self.accounts.lock().unwrap().push(chat.account.clone());
        self.hosts.lock().unwrap().push(chat.hosts.clone());
        self.proposes.lock().unwrap().push(chat.proposes);
        self.chat_models
            .lock()
            .unwrap()
            .push((chat.model.clone(), chat.effort.clone()));
        Ok(aitvaras_chat::Launched {
            agent: self.launch(kind, cwd, start, mode).await?,
            connection: None,
            missing_tools: None,
            told_tools: true,
            local: kind == AgentKind::Pi && !self.early.load(Ordering::SeqCst),
            window: Some(self.window.load(Ordering::SeqCst)).filter(|w| *w > 0),
        })
    }

    async fn launch(
        &self,
        kind: AgentKind,
        cwd: &Path,
        start: SessionStart,
        mode: aitvaras_chat::LaunchMode,
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        if self.missing.lock().unwrap().contains(&kind) {
            return Err(LaunchError::NotInstalled(kind));
        }
        self.kinds.lock().unwrap().push(kind);
        self.cwds.lock().unwrap().push(cwd.to_path_buf());
        self.starts.lock().unwrap().push(start);
        self.modes.lock().unwrap().push(mode);
        let agent = FakeAgent::new();
        agent.no_ack.store(
            self.no_ack.load(std::sync::atomic::Ordering::SeqCst),
            std::sync::atomic::Ordering::SeqCst,
        );
        self.agents.lock().unwrap().push(agent.clone());
        Ok(agent)
    }

    async fn can_resume(
        &self,
        _kind: AgentKind,
        _cwd: &Path,
        _mode: aitvaras_chat::LaunchMode,
        _chat: ChatId,
        _session: &str,
    ) -> bool {
        !self.no_resume.load(std::sync::atomic::Ordering::SeqCst)
    }

    async fn kept_chats(&self) -> Vec<ChatId> {
        self.kept.lock().unwrap().clone()
    }

    async fn forget_chat(&self, chat: ChatId) {
        self.forgotten.lock().unwrap().push(chat);
    }

    fn local_models(&self) -> Option<Arc<dyn aitvaras_chat::LocalModels>> {
        self.local.lock().unwrap().clone()
    }

    async fn cli_version(&self, _kind: AgentKind) -> Option<String> {
        self.version.lock().unwrap().clone()
    }

    async fn models(
        &self,
        _backend: &aitvaras_chat::Backend,
    ) -> Result<Vec<aitvaras_agents::ModelInfo>, LaunchError> {
        self.model_reads
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.models_fail.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(LaunchError::Failed("no answer".into()));
        }
        let models = self.models.lock().unwrap().clone();
        let wait = self.models_wait.lock().unwrap().clone();
        if let Some(wait) = wait {
            wait.notified().await;
        }
        Ok(models)
    }

    fn reviewer(
        &self,
        backend: &aitvaras_chat::Backend,
        model: &str,
    ) -> Option<aitvaras_review::agent::Launch> {
        // As the real launcher: local models have none.
        if backend.kind == AgentKind::Pi {
            return None;
        }
        self.review_models.lock().unwrap().push(model.to_owned());
        let says = self.review.lock().unwrap().clone();
        if says == Says::NoReviewer {
            return None;
        }
        Some(self.one_shot(says))
    }

    fn helper(
        &self,
        backend: &aitvaras_chat::Backend,
        model: &str,
        effort: &str,
    ) -> Option<aitvaras_review::agent::Launch> {
        let run = (backend.kind, model.to_owned(), effort.to_owned());
        self.helpers.lock().unwrap().push(run);
        Some(self.one_shot(Says::Unclear))
    }
}

impl FakeLauncher {
    fn one_shot(&self, says: Says) -> aitvaras_review::agent::Launch {
        let explains = Arc::clone(&self.explains);
        let helper_prompts = Arc::clone(&self.helper_prompts);
        let prompts = Arc::clone(&self.prompts);
        let held = self.held.lock().unwrap().clone();
        let (name, name_prompts) = (Arc::clone(&self.name), Arc::clone(&self.name_prompts));
        let runs = Arc::clone(&self.runs);
        Box::new(move || {
            let explains = Arc::clone(&explains);
            let helper_prompts = Arc::clone(&helper_prompts);
            let runs = Arc::clone(&runs);
            let (says, prompts, held) = (says.clone(), Arc::clone(&prompts), held.clone());
            let (name, name_prompts) = (Arc::clone(&name), Arc::clone(&name_prompts));
            Box::pin(async move {
                let agent = FakeAgent::new();
                runs.lock().unwrap().push(agent.clone());
                let run = agent.clone();
                tokio::spawn(async move {
                    let prompt = loop {
                        if let Some(prompt) = run.sent().pop() {
                            break prompt;
                        }
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    };
                    let naming = prompt.starts_with("Name a chat");
                    let explaining = prompt.contains("<command-");
                    let kept = if naming {
                        &name_prompts
                    } else if explaining {
                        &helper_prompts
                    } else {
                        &prompts
                    };
                    kept.lock().unwrap().push(prompt.clone());
                    if let Some(held) = held {
                        held.acquire().await.unwrap().forget();
                    }
                    let fence = prompt
                        .split(if explaining { "<command-" } else { "<call-" })
                        .nth(1)
                        .and_then(|rest| rest.split('>').next())
                        .unwrap_or_default()
                        .to_owned();
                    let text = match says {
                        _ if naming => name.lock().unwrap().clone(),
                        _ if explaining => explains.lock().unwrap().replace("{fence}", &fence),
                        Says::Allow => format!("ALLOW {fence}"),
                        Says::Unclear => "I am not sure.".to_owned(),
                        _ => format!("Not asked for.\nVERDICT {fence}: BLOCK: {BLOCK_REASON}"),
                    };
                    run.emit(aitvaras_agents::AgentEvent::Message {
                        item: "review".into(),
                        role: aitvaras_agents::Role::Assistant,
                        text,
                        input: None,
                        commentary: false,
                    });
                    run.end_turn();
                });
                Ok(agent as Arc<dyn Agent>)
            })
        })
    }
}

pub fn input(n: u8) -> InputId {
    scenario::input_id(n)
}

/// A [`FakeLauncher`] whose launches wait until the test opens the gate,
/// like a CLI that is slow to start.
#[derive(Debug)]
pub struct GatedLauncher {
    pub inner: FakeLauncher,
    gate: tokio::sync::Semaphore,
    pub waiting: std::sync::atomic::AtomicUsize,
}

impl GatedLauncher {
    pub fn new() -> Arc<Self> {
        Arc::new(GatedLauncher {
            inner: FakeLauncher::default(),
            gate: tokio::sync::Semaphore::new(0),
            waiting: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    pub fn open(&self) {
        self.gate.add_permits(1_000);
    }

    /// Lets the next `n` launches through.
    pub fn allow(&self, n: usize) {
        self.gate.add_permits(n);
    }
}

#[async_trait]
impl Launcher for GatedLauncher {
    async fn counts_as_local(&self, backend: &aitvaras_chat::Backend, model: &str) -> Option<bool> {
        self.inner.counts_as_local(backend, model).await
    }

    async fn launch_chat(
        &self,
        kind: AgentKind,
        cwd: &Path,
        start: SessionStart,
        mode: aitvaras_chat::LaunchMode,
        _chat: &aitvaras_chat::ChatLaunch,
    ) -> Result<aitvaras_chat::Launched, LaunchError> {
        Ok(aitvaras_chat::Launched {
            agent: self.launch(kind, cwd, start, mode).await?,
            connection: None,
            missing_tools: None,
            told_tools: true,
            local: kind == AgentKind::Pi && !self.inner.early.load(Ordering::SeqCst),
            window: None,
        })
    }

    async fn launch(
        &self,
        kind: AgentKind,
        cwd: &Path,
        start: SessionStart,
        mode: aitvaras_chat::LaunchMode,
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        self.gate.acquire().await.unwrap().forget();
        self.inner.launch(kind, cwd, start, mode).await
    }

    async fn cli_version(&self, kind: AgentKind) -> Option<String> {
        self.inner.cli_version(kind).await
    }

    async fn models(
        &self,
        backend: &aitvaras_chat::Backend,
    ) -> Result<Vec<aitvaras_agents::ModelInfo>, LaunchError> {
        self.inner.models(backend).await
    }
}

/// Waits until the agent got `n` messages. What an agent receives isn't a
/// store change, so this looks again every few milliseconds.
pub async fn wait_sent(agent: &FakeAgent, n: usize) -> Vec<String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let sent = agent.sent();
        if sent.len() >= n {
            assert_eq!(sent.len(), n, "more messages than expected: {sent:?}");
            return sent;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {n} messages: {sent:?}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Waits for in-memory state that isn't a store change (what a fake agent
/// or launcher saw), looking again every few milliseconds.
pub async fn poll(what: &str, ready: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Stands for the 20 seconds the model has after an outage.
pub const WINDOW: Duration = Duration::from_millis(400);

/// A device's network, which a test takes away.
#[derive(Default)]
pub struct FakeNetwork(Mutex<aitvaras_chat::Route>);

impl aitvaras_chat::Network for FakeNetwork {
    fn route(&self) -> aitvaras_chat::Route {
        *self.0.lock().unwrap()
    }
}

impl FakeNetwork {
    /// The address in one network or another; 0 takes it away.
    pub fn set(&self, last: u8) {
        self.0.lock().unwrap().v4 = (last > 0).then(|| std::net::Ipv4Addr::new(192, 0, 2, last));
    }

    /// Long enough for the chats to notice both.
    pub async fn outage(&self) {
        self.set(0);
        tokio::time::sleep(WINDOW).await;
        self.set(1);
    }
}

/// Lets the chats watch such a network, which is there.
pub fn watched(s: &Setup) -> Arc<FakeNetwork> {
    let network = Arc::new(FakeNetwork::default());
    network.set(1);
    s.service.set_reconnect_after(WINDOW);
    s.service.watch_network(network.clone());
    network
}

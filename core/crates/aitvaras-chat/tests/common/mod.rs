//! Test harness: a store, the policy engine and the chat service, with
//! agents from recorded CLI sessions or a scripted fake.

#![allow(dead_code, clippy::unwrap_used)]

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_agents::claude::ClaudeAdapter;
use aitvaras_agents::codex::CodexAdapter;
use aitvaras_agents::launch::{LaunchSpec, Profile};
use aitvaras_agents::transcript::Row;
use aitvaras_agents::{
    Agent, AgentError, AgentEvent, AgentKind, Answer, CapabilityTable, CatchUp, InputId,
    PermissionPolicy, RequestId, SessionStart, TurnInput, TurnOutcome,
};
use aitvaras_chat::{ChatService, LaunchError, Launcher};
use aitvaras_model::{ApprovalCard, ChatId, IdSource};
use aitvaras_policy::{Engine, ToolRegistry};
use aitvaras_store::chats::{self, ChatRecord};
use aitvaras_store::{Store, StoreConfig, activity, approvals};
use aitvaras_testkit::record::CODEX_MODEL;
use aitvaras_testkit::replay::Process;
use aitvaras_testkit::scenario::{self, PROJECT, Step};
use aitvaras_testkit::{End, Fixture, ManualClock, RecordingNotifier, Replay, SequentialIds};
use async_trait::async_trait;
use tokio::sync::mpsc;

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
}

pub fn open_store(dir: &Path, ids: Arc<SequentialIds>) -> Store {
    Store::open(StoreConfig {
        path: dir.join("core.sqlite"),
        clock: ManualClock::new(),
        ids,
        readers: 2,
    })
    .unwrap()
}

pub async fn setup(launcher: Arc<dyn Launcher>) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let ids = SequentialIds::new();
    let store = open_store(dir.path(), ids.clone());
    reopen(store, ids, Arc::new(InputIds::default()), dir, launcher).await
}

/// A service on an existing store, as after an app restart.
pub async fn reopen(
    store: Store,
    ids: Arc<SequentialIds>,
    inputs: Arc<InputIds>,
    dir: tempfile::TempDir,
    launcher: Arc<dyn Launcher>,
) -> Setup {
    let engine = Engine::new(store.clone(), ToolRegistry::new(), RecordingNotifier::new());
    engine.recover().await.unwrap();
    let service = ChatService::new(
        store.clone(),
        engine.clone(),
        launcher,
        dir.path().join("workspace"),
        inputs.clone(),
    );
    service.recover().await.unwrap();
    Setup {
        service,
        store,
        engine,
        ids,
        inputs,
        dir,
    }
}

impl Setup {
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

    pub fn entries(&self) -> Vec<aitvaras_model::ActivityEntry> {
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
            match tokio::time::timeout_at(deadline, changes.recv()).await {
                Ok(_) => {}
                Err(_) => panic!("timed out waiting for {what}"),
            }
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
        let scenario = scenario::find(kind, name).unwrap();
        let dir = match kind {
            AgentKind::Claude => "claude",
            AgentKind::Codex => "codex",
        };
        Arc::new(ReplayLauncher {
            policy: scenario.policy,
            replay: Arc::new(Replay::new(&Fixture::named(dir, name), End::Hang)),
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
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        Err(LaunchError::NotInstalled(kind))
    }
}

/// Hands out scripted agents; the test drives their events.
#[derive(Debug, Default)]
pub struct FakeLauncher {
    pub agents: Mutex<Vec<Arc<FakeAgent>>>,
    pub starts: Mutex<Vec<SessionStart>>,
}

impl FakeLauncher {
    pub fn latest(&self) -> Arc<FakeAgent> {
        self.agents.lock().unwrap().last().cloned().unwrap()
    }

    pub fn launched(&self) -> usize {
        self.agents.lock().unwrap().len()
    }
}

#[async_trait]
impl Launcher for FakeLauncher {
    async fn launch(
        &self,
        _kind: AgentKind,
        _cwd: &Path,
        start: SessionStart,
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        self.starts.lock().unwrap().push(start);
        let agent = FakeAgent::new();
        self.agents.lock().unwrap().push(agent.clone());
        Ok(agent)
    }
}

#[derive(Debug)]
pub struct FakeAgent {
    tx: mpsc::UnboundedSender<AgentEvent>,
    rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<AgentEvent>>,
    pub answers: Mutex<Vec<(String, Answer)>>,
    pub sent: Mutex<Vec<String>>,
    ended: AtomicBool,
    pub interrupted: AtomicBool,
}

impl FakeAgent {
    fn new() -> Arc<Self> {
        let (tx, rx) = mpsc::unbounded_channel();
        Arc::new(FakeAgent {
            tx,
            rx: tokio::sync::Mutex::new(rx),
            answers: Mutex::new(Vec::new()),
            sent: Mutex::new(Vec::new()),
            ended: AtomicBool::new(false),
            interrupted: AtomicBool::new(false),
        })
    }

    pub fn emit(&self, event: AgentEvent) {
        self.tx.send(event).unwrap();
    }

    pub fn end_turn(&self) {
        self.emit(turn_ended(TurnOutcome::Completed));
    }

    pub fn request(&self, id: &str, tool: &str) {
        self.emit(AgentEvent::Request {
            id: RequestId(id.into()),
            call: Some(format!("call-{id}")),
            kind: aitvaras_agents::RequestKind::Approval {
                tool: tool.into(),
                input: serde_json::json!({ "command": "make test" }),
            },
        });
    }

    pub fn answers(&self) -> Vec<(String, Answer)> {
        self.answers.lock().unwrap().clone()
    }
}

pub fn turn_ended(outcome: TurnOutcome) -> AgentEvent {
    AgentEvent::TurnEnded {
        inputs: vec![],
        outcome,
        without_answer: false,
        fork_point: None,
    }
}

#[async_trait]
impl Agent for FakeAgent {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn capabilities(&self) -> &'static CapabilityTable {
        &aitvaras_agents::claude::CAPABILITIES
    }

    async fn start(&self, _start: SessionStart) -> Result<(), AgentError> {
        Ok(())
    }

    async fn send(&self, input: TurnInput) -> Result<CatchUp, AgentError> {
        self.sent.lock().unwrap().push(input.text);
        let _ = self.tx.send(AgentEvent::InputAccepted { input: input.id });
        Ok(CatchUp::None)
    }

    async fn next_event(&self) -> Option<AgentEvent> {
        if self.ended.load(Ordering::SeqCst) {
            return None;
        }
        let event = self.rx.lock().await.recv().await?;
        if matches!(event, AgentEvent::Exited { .. }) {
            self.ended.store(true, Ordering::SeqCst);
        }
        Some(event)
    }

    async fn answer(&self, request: &RequestId, answer: Answer) -> Result<(), AgentError> {
        if self.ended.load(Ordering::SeqCst) {
            return Err(AgentError::InvalidState("exited"));
        }
        self.answers
            .lock()
            .unwrap()
            .push((request.0.clone(), answer));
        let _ = self.tx.send(AgentEvent::RequestResolved {
            id: request.clone(),
        });
        Ok(())
    }

    async fn interrupt(&self) -> Result<(), AgentError> {
        self.interrupted.store(true, Ordering::SeqCst);
        let _ = self.tx.send(turn_ended(TurnOutcome::Interrupted));
        Ok(())
    }

    async fn compact(&self) -> Result<(), AgentError> {
        Ok(())
    }

    async fn set_policy(&self, _policy: PermissionPolicy) -> Result<(), AgentError> {
        Ok(())
    }

    async fn shutdown(&self) {}
}

pub fn input(n: u8) -> InputId {
    scenario::input_id(n)
}

//! Chat helpers: a core whose agents are scripted fakes, and mirrors of the
//! chats list and of a transcript window.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_agents::{Agent, AgentEvent, AgentKind, Role, SessionStart};
use aitvaras_chat::{LaunchError, Launcher};
use aitvaras_testkit::{FakeAgent, ManualClock, RecordingNotifier, SequentialIds};
use aitvaras_viewmodels::markdown::{MdBlock, MdBlockKind};
use aitvaras_viewmodels::{
    AgentSource, ChatSummary, ChatsListener, ChatsPatch, Core, CoreConfig, StreamChange, Streaming,
    SubchatRow, SubchatsListener, SubchatsPatch, TranscriptListener, TranscriptLive,
    TranscriptPatch, TranscriptRow,
};
use async_trait::async_trait;

use super::{Deliveries, Harness};

/// Hands out fake agents; the test drives their events.
#[derive(Debug, Default)]
pub struct FakeLauncher {
    agents: Mutex<Vec<Arc<FakeAgent>>>,
    /// Launches fail, as when the agent can't run on this device.
    pub refuse: std::sync::atomic::AtomicBool,
    /// What `models` answers; empty: the CLI can't list them.
    pub models: Mutex<Vec<aitvaras_agents::ModelInfo>>,
    /// Pi's models count as local.
    pub counts_local: std::sync::atomic::AtomicBool,
    /// Where chats on Pi get their models.
    pub local: Mutex<Option<Arc<dyn aitvaras_chat::LocalModels>>>,
}

impl FakeLauncher {
    pub fn launched(&self) -> usize {
        self.agents.lock().unwrap().len()
    }

    /// The agent of the chat started last. Waits until it's launched.
    pub async fn latest(&self) -> Arc<FakeAgent> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(agent) = self.agents.lock().unwrap().last().cloned() {
                return agent;
            }
            assert!(tokio::time::Instant::now() < deadline, "no agent launched");
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}

#[async_trait]
impl Launcher for FakeLauncher {
    async fn counts_as_local(
        &self,
        backend: &aitvaras_chat::Backend,
        _model: &str,
    ) -> Option<bool> {
        Some(
            backend.kind == AgentKind::Pi
                && self.counts_local.load(std::sync::atomic::Ordering::SeqCst),
        )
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
            local: kind == AgentKind::Pi
                && self.counts_local.load(std::sync::atomic::Ordering::SeqCst),
            window: None,
        })
    }

    fn local_models(&self) -> Option<Arc<dyn aitvaras_chat::LocalModels>> {
        self.local.lock().unwrap().clone()
    }

    async fn launch(
        &self,
        _kind: AgentKind,
        _cwd: &Path,
        _start: SessionStart,
        _mode: aitvaras_chat::LaunchMode,
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        if self.refuse.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(LaunchError::NotInstalled(AgentKind::Claude));
        }
        let agent = FakeAgent::new();
        self.agents.lock().unwrap().push(agent.clone());
        Ok(agent)
    }

    async fn models(
        &self,
        backend: &aitvaras_chat::Backend,
    ) -> Result<Vec<aitvaras_agents::ModelInfo>, LaunchError> {
        let models = self.models.lock().unwrap().clone();
        if models.is_empty() {
            return Err(LaunchError::NotInstalled(backend.kind));
        }
        Ok(models)
    }

    /// The Auto reviewer blocks every change: each review run answers
    /// with something it can't read, which blocks (D33).
    fn reviewer(
        &self,
        _backend: &aitvaras_chat::Backend,
        _model: &str,
    ) -> Option<aitvaras_chat::reviewer::agent::Launch> {
        Some(Box::new(|| {
            Box::pin(async {
                let agent = FakeAgent::new();
                agent.emit(AgentEvent::Message {
                    item: "review".into(),
                    role: Role::Assistant,
                    text: "BLOCK".into(),
                    input: None,
                    commentary: false,
                });
                agent.end_turn();
                Ok(agent as Arc<dyn Agent>)
            })
        }))
    }
}

pub struct ChatHarness {
    pub h: Harness,
    pub launcher: Arc<FakeLauncher>,
}

pub async fn open_chats() -> ChatHarness {
    let dir = tempfile::tempdir().unwrap();
    let notifier = RecordingNotifier::new();
    let launcher = Arc::new(FakeLauncher::default());
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.frame = Duration::from_millis(1);
    config.clock = Some(ManualClock::new());
    config.ids = Some(SequentialIds::new());
    config.agents = AgentSource::Custom {
        launcher: launcher.clone(),
        input_ids: SequentialIds::new(),
    };
    let core: Arc<Core> = Core::open(config, notifier.clone()).await.unwrap();
    ChatHarness {
        h: Harness {
            core,
            notifier,
            dir,
        },
        launcher,
    }
}

pub fn message(item: &str, text: &str) -> AgentEvent {
    AgentEvent::Message {
        item: item.into(),
        role: Role::Assistant,
        text: text.into(),
        commentary: false,
        input: None,
    }
}

/// The app's copy of the chats list.
#[derive(Clone)]
pub struct ChatsMirror {
    pub chats: Arc<Mutex<Vec<ChatSummary>>>,
    pub deliveries: Deliveries,
}

impl ChatsMirror {
    pub fn new() -> Arc<Self> {
        Arc::new(ChatsMirror {
            chats: Arc::default(),
            deliveries: Deliveries::new(),
        })
    }

    pub fn chats(&self) -> Vec<ChatSummary> {
        self.chats.lock().unwrap().clone()
    }

    pub fn get(&self, id: &str) -> Option<ChatSummary> {
        self.chats().into_iter().find(|chat| chat.id == id)
    }
}

impl ChatsListener for ChatsMirror {
    fn on_patches(&self, patches: Vec<ChatsPatch>) {
        {
            let mut chats = self.chats.lock().unwrap();
            for patch in patches {
                match patch {
                    ChatsPatch::Reset { chats: all } => *chats = all,
                    ChatsPatch::Insert { index, chat } => chats.insert(index as usize, chat),
                    ChatsPatch::Remove { index } => {
                        chats.remove(index as usize);
                    }
                    ChatsPatch::Update { index, chat } => chats[index as usize] = chat,
                }
            }
        }
        self.deliveries.bump();
    }
}

/// The app's copy of a transcript window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transcript {
    pub rows: Vec<TranscriptRow>,
    pub total: u64,
    pub newer: u64,
    pub live: Option<TranscriptLive>,
    pub streaming: Option<Streaming>,
}

impl Transcript {
    pub fn seqs(&self) -> Vec<u64> {
        self.rows.iter().map(|row| row.seq).collect()
    }

    /// The streaming text's blocks, committed then tail.
    pub fn streaming_blocks(&self) -> Option<Vec<MdBlock>> {
        self.streaming.as_ref().map(|streaming| {
            let mut blocks = streaming.committed.clone();
            blocks.extend(streaming.tail.iter().cloned());
            blocks
        })
    }

    /// The streaming text's words, without formatting.
    pub fn streaming_text(&self) -> Option<String> {
        self.streaming_blocks().map(|blocks| {
            blocks
                .iter()
                .filter_map(|block| match &block.kind {
                    MdBlockKind::Paragraph { spans } | MdBlockKind::Heading { spans, .. } => Some(
                        spans
                            .iter()
                            .map(|span| span.text.as_str())
                            .collect::<String>(),
                    ),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n\n")
        })
    }

    pub fn apply(&mut self, patch: TranscriptPatch) {
        match patch {
            TranscriptPatch::Reset {
                rows,
                total,
                newer,
                live,
                streaming,
            } => {
                *self = Transcript {
                    rows,
                    total,
                    newer,
                    live: Some(live),
                    streaming,
                };
            }
            TranscriptPatch::Append { rows } => self.rows.extend(rows),
            TranscriptPatch::Prepend { rows } => {
                self.rows.splice(0..0, rows);
            }
            TranscriptPatch::TrimFront { count } => {
                self.rows.drain(..count as usize);
            }
            TranscriptPatch::TrimBack { count } => {
                let keep = self.rows.len() - count as usize;
                self.rows.truncate(keep);
            }
            TranscriptPatch::Update { rows } => {
                for row in rows {
                    let index = self
                        .rows
                        .iter()
                        .position(|r| r.seq == row.seq)
                        .unwrap_or_else(|| panic!("update for seq {} not in window", row.seq));
                    self.rows[index] = row;
                }
            }
            TranscriptPatch::Counts { total, newer } => {
                self.total = total;
                self.newer = newer;
            }
            TranscriptPatch::Live { live } => self.live = Some(live),
            TranscriptPatch::Stream { change } => match change {
                StreamChange::Start { streaming } => self.streaming = Some(streaming),
                StreamChange::Grow { committed, tail } => {
                    let streaming = self
                        .streaming
                        .as_mut()
                        .expect("a stream grows only after it started");
                    streaming.committed.extend(committed);
                    streaming.tail = tail;
                }
                StreamChange::End => {
                    assert!(
                        self.streaming.take().is_some(),
                        "a stream ends only after it started"
                    );
                }
            },
        }
    }
}

#[derive(Clone)]
pub struct TranscriptMirror {
    pub window: Arc<Mutex<Transcript>>,
    pub patches: Arc<Mutex<Vec<TranscriptPatch>>>,
    pub deliveries: Deliveries,
}

impl TranscriptMirror {
    pub fn new() -> Arc<Self> {
        Arc::new(TranscriptMirror {
            window: Arc::new(Mutex::new(Transcript {
                rows: Vec::new(),
                total: 0,
                newer: 0,
                live: None,
                streaming: None,
            })),
            patches: Arc::default(),
            deliveries: Deliveries::new(),
        })
    }

    pub fn window(&self) -> Transcript {
        self.window.lock().unwrap().clone()
    }

    pub fn patches(&self) -> Vec<TranscriptPatch> {
        self.patches.lock().unwrap().clone()
    }
}

impl TranscriptListener for TranscriptMirror {
    fn on_patches(&self, patches: Vec<TranscriptPatch>) {
        {
            let mut window = self.window.lock().unwrap();
            for patch in patches.clone() {
                window.apply(patch);
            }
        }
        self.patches.lock().unwrap().extend(patches);
        self.deliveries.bump();
    }
}

/// The app's copy of a parent's rows of its subchats on one device.
pub struct SubchatsMirror {
    rows: Mutex<Vec<SubchatRow>>,
    pub deliveries: Deliveries,
}

impl SubchatsMirror {
    pub fn new() -> Arc<Self> {
        Arc::new(SubchatsMirror {
            rows: Mutex::default(),
            deliveries: Deliveries::new(),
        })
    }

    pub fn rows(&self) -> Vec<SubchatRow> {
        self.rows.lock().unwrap().clone()
    }

    pub fn get(&self, id: &str) -> Option<SubchatRow> {
        self.rows().into_iter().find(|row| row.chat.id == id)
    }
}

impl SubchatsListener for SubchatsMirror {
    fn on_patches(&self, patches: Vec<SubchatsPatch>) {
        {
            let mut rows = self.rows.lock().unwrap();
            for patch in patches {
                match patch {
                    SubchatsPatch::Reset { subchats } => *rows = subchats,
                    SubchatsPatch::Insert { index, subchat } => {
                        rows.insert(index as usize, subchat);
                    }
                    SubchatsPatch::Remove { index } => {
                        rows.remove(index as usize);
                    }
                    SubchatsPatch::Update { index, subchat } => rows[index as usize] = subchat,
                }
            }
        }
        self.deliveries.bump();
    }
}

/// A PNG's header, all a size reader looks at.
pub fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    bytes
}

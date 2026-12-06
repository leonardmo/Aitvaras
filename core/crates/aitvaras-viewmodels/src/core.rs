//! The core as an app sees it: subscriptions to screens, and actions.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use std::collections::BTreeMap;

use aitvaras_chat::{ChatError, ChatService, CliLauncher, LaunchError, Launcher};
use aitvaras_model::{
    ApprovalScope, CardId, ChatId, IdSource, InvocationId, Mode, Notifier, ProjectId, Provenance,
    RandomIds, Trigger,
};
use aitvaras_policy::{Engine, ToolCall, ToolRegistry};
use aitvaras_store::{SharedClock, Store, StoreConfig, activity};
use aitvaras_sync::SystemClock;
use tokio::runtime::Handle;
use tokio::sync::watch;

use crate::activity::{ActivityListener, ActivityScreen, ActivitySearch, WindowRequest};
use crate::approvals::{ApprovalsListener, ApprovalsScreen};
use crate::chats::{ChatAgent, ChatsListener, ChatsScreen};
use crate::demo::{DemoAction, DemoTool};
use crate::error::CoreError;
use crate::mcp_servers::{McpServerInput, McpServersListener, McpServersScreen};
use crate::metrics::{Metrics, MetricsSnapshot};
use crate::projects::{ProjectRow, ProjectsListener, ProjectsScreen};
use crate::subscription::{Subscription, WindowSubscription, spawn};
use crate::transcript::{TranscriptListener, TranscriptScreen};

/// Longest project name, in characters.
pub const MAX_PROJECT_NAME: usize = 200;

/// Most search hits returned at once.
pub const MAX_SEARCH_HITS: u32 = 500;

#[derive(Clone)]
pub struct CoreConfig {
    /// The database file. Its directory must exist.
    pub db_path: PathBuf,
    /// The shortest gap between two batches to one screen. One display
    /// frame (8 ms at 120 Hz) by default.
    pub frame: Duration,
    /// Physical time; the system clock when `None`. Tests inject a fake.
    pub clock: Option<SharedClock>,
    /// ID source; random UUIDv7 when `None`. Tests inject a fake.
    pub ids: Option<Arc<dyn IdSource>>,
    /// Folders for projects without one of their own (General):
    /// `<workspace>/general`. `projects/` next to the database when `None`.
    pub workspace: Option<PathBuf>,
    /// How agents start.
    pub agents: AgentSource,
}

/// Where chats get their agents.
#[derive(Clone, Debug)]
pub enum AgentSource {
    /// The Claude Code and Codex CLIs installed on this device.
    Installed,
    /// None: every chat says agents are off. For isolated profiles that
    /// must not start anything.
    Disabled,
    /// A test launcher, with the IDs its recordings expect for messages.
    Custom {
        launcher: Arc<dyn Launcher>,
        input_ids: Arc<dyn IdSource>,
    },
}

/// Starts nothing.
#[derive(Debug)]
struct DisabledLauncher;

#[async_trait::async_trait]
impl Launcher for DisabledLauncher {
    async fn launch(
        &self,
        kind: aitvaras_agents::AgentKind,
        _cwd: &std::path::Path,
        _start: aitvaras_agents::SessionStart,
    ) -> Result<Arc<dyn aitvaras_agents::Agent>, LaunchError> {
        Err(LaunchError::Failed(format!(
            "Agents are turned off in this profile, so {} didn't start.",
            aitvaras_chat::agent_title(kind)
        )))
    }
}

impl CoreConfig {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        CoreConfig {
            db_path: db_path.into(),
            frame: Duration::from_millis(8),
            clock: None,
            ids: None,
            workspace: None,
            agents: AgentSource::Installed,
        }
    }
}

impl fmt::Debug for CoreConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoreConfig")
            .field("db_path", &self.db_path)
            .field("frame", &self.frame)
            .finish_non_exhaustive()
    }
}

/// One per app process. Cheap to share (`Arc`).
pub struct Core {
    store: Store,
    engine: Arc<Engine>,
    chats: Arc<ChatService>,
    runtime: Handle,
    frame: Duration,
    metrics: Arc<Metrics>,
    /// Numbers demo calls ("Note 3"), so their entries can be told apart.
    demo_count: AtomicU64,
}

impl fmt::Debug for Core {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Core").finish_non_exhaustive()
    }
}

impl Core {
    /// Opens (or creates) the database and gets the policy ready. Must run
    /// inside a Tokio runtime; subscriptions run on that runtime.
    pub async fn open(
        config: CoreConfig,
        notifier: Arc<dyn Notifier>,
    ) -> Result<Arc<Core>, CoreError> {
        let workspace = config.workspace.clone().unwrap_or_else(|| {
            config
                .db_path
                .parent()
                .map_or_else(|| PathBuf::from("projects"), |dir| dir.join("projects"))
        });
        let store_config = StoreConfig {
            path: config.db_path,
            clock: config.clock.unwrap_or_else(|| Arc::new(SystemClock)),
            ids: config.ids.unwrap_or_else(|| Arc::new(RandomIds)),
            readers: 4,
        };
        let store = tokio::task::spawn_blocking(move || Store::open(store_config))
            .await
            .map_err(|_| CoreError::Storage {
                message: "opening the database was cancelled".into(),
            })??;
        let mut tools = ToolRegistry::new();
        for tool in DemoTool::all() {
            tools.register(Arc::new(tool));
        }
        let engine = Engine::new(store.clone(), tools, notifier);
        engine.recover().await?;
        let (launcher, input_ids): (Arc<dyn Launcher>, Arc<dyn IdSource>) = match config.agents {
            AgentSource::Installed => (
                Arc::new(CliLauncher::from_environment()),
                Arc::new(RandomIds),
            ),
            AgentSource::Disabled => (Arc::new(DisabledLauncher), Arc::new(RandomIds)),
            AgentSource::Custom {
                launcher,
                input_ids,
            } => (launcher, input_ids),
        };
        let chats = ChatService::new(
            store.clone(),
            engine.clone(),
            launcher,
            workspace,
            input_ids,
        );
        chats.recover().await?;
        Ok(Arc::new(Core {
            store,
            engine,
            chats,
            runtime: Handle::current(),
            frame: config.frame,
            metrics: Arc::new(Metrics::default()),
            demo_count: AtomicU64::new(0),
        }))
    }

    pub fn subscribe_projects(&self, listener: Arc<dyn ProjectsListener>) -> Subscription {
        let (_keep, request) = watch::channel(());
        spawn(
            &self.runtime,
            ProjectsScreen { listener },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    /// Settings → MCP servers.
    pub fn subscribe_mcp_servers(&self, listener: Arc<dyn McpServersListener>) -> Subscription {
        let (_keep, request) = watch::channel(());
        spawn(
            &self.runtime,
            McpServersScreen { listener },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    /// Adds a server the user entered. Agents don't call this: their
    /// changes are proposals (D16).
    pub async fn add_mcp_server(&self, input: McpServerInput) -> Result<String, CoreError> {
        let definition = input.definition();
        let all_projects = input.all_projects;
        let id = self
            .store
            .write(move |ctx| ctx.put_mcp_server(None, &definition, all_projects))
            .await?;
        Ok(id.to_string())
    }

    pub async fn delete_mcp_server(&self, server: &str) -> Result<(), CoreError> {
        let server = mcp_server_id(server)?;
        self.store
            .write(move |ctx| ctx.delete_mcp_server(server))
            .await?;
        Ok(())
    }

    /// Switches a server on or off in one project.
    pub async fn set_mcp_server_on(
        &self,
        server: &str,
        project: &str,
        on: bool,
    ) -> Result<(), CoreError> {
        let server = mcp_server_id(server)?;
        let project = project_id(project)?;
        self.store
            .write(move |ctx| {
                if aitvaras_store::mcp::get_mcp_server(ctx.conn(), server)?.is_none() {
                    return Err(aitvaras_store::StoreError::NotFound("MCP server"));
                }
                if aitvaras_store::ops::get_project(ctx.conn(), project)?.is_none() {
                    return Err(aitvaras_store::StoreError::NotFound("project"));
                }
                ctx.set_mcp_server_enabled(server, project, on)
            })
            .await?;
        Ok(())
    }

    pub fn subscribe_approvals(&self, listener: Arc<dyn ApprovalsListener>) -> Subscription {
        let (_keep, request) = watch::channel(());
        spawn(
            &self.runtime,
            ApprovalsScreen { listener },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    pub fn subscribe_activity(
        &self,
        window: WindowRequest,
        listener: Arc<dyn ActivityListener>,
    ) -> WindowSubscription {
        let (sender, request) = watch::channel(window);
        let subscription = spawn(
            &self.runtime,
            ActivityScreen {
                listener,
                metrics: self.metrics.clone(),
            },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        );
        WindowSubscription {
            subscription,
            window: sender,
        }
    }

    /// Every chat, newest activity first.
    pub fn subscribe_chats(&self, listener: Arc<dyn ChatsListener>) -> Subscription {
        let (_keep, request) = watch::channel(());
        spawn(
            &self.runtime,
            ChatsScreen { listener },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    /// One chat's transcript as a window. An unknown chat shows as empty.
    pub fn subscribe_transcript(
        &self,
        chat: &str,
        window: WindowRequest,
        listener: Arc<dyn TranscriptListener>,
    ) -> Result<WindowSubscription, CoreError> {
        let chat = chat_id(chat)?;
        let (sender, request) = watch::channel(window);
        let subscription = spawn(
            &self.runtime,
            TranscriptScreen {
                chat,
                service: self.chats.clone(),
                listener,
                metrics: self.metrics.clone(),
            },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        );
        Ok(WindowSubscription {
            subscription,
            window: sender,
        })
    }

    /// Creates a chat in `project` and sends its first message. Returns
    /// the chat's ID.
    pub async fn start_chat(
        &self,
        project: &str,
        agent: ChatAgent,
        text: &str,
    ) -> Result<String, CoreError> {
        let project = project_id(project)?;
        let chat = self.chats.start_chat(project, agent.kind(), text).await?;
        Ok(chat.to_string())
    }

    /// Sends a message. Refused while a turn runs.
    pub async fn send_message(&self, chat: &str, text: &str) -> Result<(), CoreError> {
        Ok(self.chats.send(chat_id(chat)?, text).await?)
    }

    /// Stops the running turn. Does nothing when none runs.
    pub async fn stop_chat(&self, chat: &str) -> Result<(), CoreError> {
        Ok(self.chats.stop(chat_id(chat)?).await?)
    }

    pub async fn answer_plan(
        &self,
        chat: &str,
        request: &str,
        approve: bool,
        feedback: Option<String>,
    ) -> Result<(), CoreError> {
        let feedback = feedback
            .map(|f| f.trim().to_owned())
            .filter(|f| !f.is_empty());
        Ok(self
            .chats
            .answer_plan(chat_id(chat)?, request, approve, feedback)
            .await?)
    }

    /// Answers the agent's questions: the chosen labels (or typed text)
    /// per question ID.
    pub async fn answer_questions(
        &self,
        chat: &str,
        request: &str,
        answers: Vec<QuestionAnswer>,
    ) -> Result<(), CoreError> {
        let answers: BTreeMap<String, Vec<String>> = answers
            .into_iter()
            .map(|answer| (answer.question, answer.values))
            .collect();
        Ok(self
            .chats
            .answer_questions(chat_id(chat)?, request, answers)
            .await?)
    }

    /// The user looked at the chat.
    pub async fn mark_chat_seen(&self, chat: &str) -> Result<(), CoreError> {
        Ok(self.chats.mark_seen(chat_id(chat)?).await?)
    }

    /// Sets (or with `None` removes) the folder a project's agents work in
    /// on this device. It must be an existing folder.
    pub async fn set_project_folder(
        &self,
        project: &str,
        folder: Option<String>,
    ) -> Result<(), CoreError> {
        Ok(self.chats.set_folder(project_id(project)?, folder).await?)
    }

    /// Ends every agent process. Call it when the app quits; turns that
    /// were running show as stopped at the next start.
    pub async fn shutdown(&self) {
        self.chats.shutdown().await;
    }

    pub async fn create_project(&self, name: &str) -> Result<ProjectRow, CoreError> {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return Err(CoreError::Invalid {
                message: "A project needs a name.".into(),
            });
        }
        if name.chars().count() > MAX_PROJECT_NAME {
            return Err(CoreError::Invalid {
                message: format!("Project names can be at most {MAX_PROJECT_NAME} characters."),
            });
        }
        let project = self
            .store
            .write(move |ctx| ctx.create_project(&name))
            .await?;
        Ok(ProjectRow::from(&project))
    }

    /// "Allow once" (`for_project` false) or "Always allow in this project".
    pub async fn approve(&self, card: &str, for_project: bool) -> Result<(), CoreError> {
        let scope = if for_project {
            ApprovalScope::Project
        } else {
            ApprovalScope::Once
        };
        Ok(self.engine.approve(card_id(card)?, scope).await?)
    }

    pub async fn deny(&self, card: &str, reason: Option<String>) -> Result<(), CoreError> {
        let reason = reason
            .map(|r| r.trim().to_owned())
            .filter(|r| !r.is_empty());
        Ok(self.engine.deny(card_id(card)?, reason).await?)
    }

    /// Requests a one-time local approval and waits for the outcome.
    pub async fn clear_activity(
        &self,
        days: u32,
        on_approval: impl FnOnce(String, String) + Send + 'static,
    ) -> Result<Option<u64>, CoreError> {
        Ok(self
            .engine
            .clear_activity(days, move |card, summary| {
                on_approval(card.to_string(), summary);
            })
            .await?)
    }

    /// Searches the activity log; at most `limit` hits, newest first.
    pub async fn search_activity(
        &self,
        query: String,
        limit: u32,
    ) -> Result<ActivitySearch, CoreError> {
        let store = self.store.clone();
        let limit = limit.min(MAX_SEARCH_HITS);
        let hits = tokio::task::spawn_blocking(move || {
            store.read(|conn| {
                let snapshot = conn.unchecked_transaction()?;
                activity::search(&snapshot, &query, limit)
            })
        })
        .await
        .map_err(|_| CoreError::Storage {
            message: "search was cancelled".into(),
        })??;
        Ok(hits.into())
    }

    /// Starts a demo tool call in the background and returns its
    /// invocation ID. A `WriteNote` waits on its card until it's answered.
    pub fn run_demo(
        &self,
        action: DemoAction,
        project: Option<String>,
    ) -> Result<String, CoreError> {
        let project = project.as_deref().map(project_id).transpose()?;
        let id = InvocationId::new(self.store.ids().as_ref());
        let n = self.demo_count.fetch_add(1, Ordering::Relaxed) + 1;
        let call = demo_call(action, project, n);
        let engine = self.engine.clone();
        self.runtime
            .spawn(async move { engine.invoke(id, call).await });
        Ok(id.to_string())
    }

    /// Adds `entries` logged demo calls, for trying long lists. Calls run
    /// concurrently so the store commits them in large groups.
    pub async fn seed_demo(&self, entries: u32) -> Result<(), CoreError> {
        const CHUNK: u32 = 512;
        let mut done = 0;
        while done < entries {
            let size = CHUNK.min(entries - done);
            let start = self
                .demo_count
                .fetch_add(u64::from(size), Ordering::Relaxed);
            let mut calls = tokio::task::JoinSet::new();
            for n in start + 1..=start + u64::from(size) {
                let engine = self.engine.clone();
                let id = InvocationId::new(self.store.ids().as_ref());
                let call = demo_call(DemoAction::Tidy, None, n);
                calls.spawn(async move { engine.invoke(id, call).await });
            }
            while let Some(result) = calls.join_next().await {
                result.map_err(|_| CoreError::Storage {
                    message: "seeding was cancelled".into(),
                })??;
            }
            done += size;
        }
        Ok(())
    }

    /// Counters for the performance budgets.
    pub fn metrics(&self) -> MetricsSnapshot {
        self.metrics.snapshot()
    }
}

fn demo_call(action: DemoAction, project: Option<ProjectId>, n: u64) -> ToolCall {
    ToolCall {
        tool: action.tool().to_owned(),
        input: action.input(n),
        project,
        provenance: Provenance {
            trigger: Trigger::User,
            ..Provenance::default()
        },
        mode: Mode::Auto,
    }
}

fn card_id(id: &str) -> Result<CardId, CoreError> {
    id.parse()
        .map_err(|_| CoreError::not_found("approval card"))
}

fn chat_id(id: &str) -> Result<ChatId, CoreError> {
    id.parse().map_err(|_| CoreError::not_found("chat"))
}

fn mcp_server_id(id: &str) -> Result<uuid::Uuid, CoreError> {
    id.parse().map_err(|_| CoreError::not_found("MCP server"))
}

/// One question's answer.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct QuestionAnswer {
    pub question: String,
    pub values: Vec<String>,
}

impl From<ChatError> for CoreError {
    fn from(error: ChatError) -> Self {
        match error {
            ChatError::NotFound(what) => CoreError::not_found(what),
            ChatError::Busy => CoreError::Invalid {
                message: "The agent is still working. Stop it or wait until it's done.".into(),
            },
            ChatError::Invalid(message) => CoreError::Invalid { message },
            ChatError::Store(error) => error.into(),
        }
    }
}

fn project_id(id: &str) -> Result<ProjectId, CoreError> {
    id.parse().map_err(|_| CoreError::not_found("project"))
}

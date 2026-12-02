//! The core as an app sees it: subscriptions to screens, and actions.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use aitvaras_model::{
    ApprovalScope, CardId, IdSource, InvocationId, Notifier, ProjectId, Provenance, RandomIds,
    Trigger,
};
use aitvaras_policy::{Engine, ToolCall, ToolRegistry};
use aitvaras_store::{SharedClock, Store, StoreConfig, activity};
use aitvaras_sync::SystemClock;
use tokio::runtime::Handle;
use tokio::sync::watch;

use crate::activity::{ActivityListener, ActivityScreen, ActivitySearch, WindowRequest};
use crate::approvals::{ApprovalsListener, ApprovalsScreen};
use crate::demo::{DemoAction, DemoTool};
use crate::error::CoreError;
use crate::metrics::{Metrics, MetricsSnapshot};
use crate::projects::{ProjectRow, ProjectsListener, ProjectsScreen};
use crate::subscription::{ActivitySubscription, Subscription, spawn};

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
}

impl CoreConfig {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        CoreConfig {
            db_path: db_path.into(),
            frame: Duration::from_millis(8),
            clock: None,
            ids: None,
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
        Ok(Arc::new(Core {
            store,
            engine,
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
    ) -> ActivitySubscription {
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
        ActivitySubscription {
            subscription,
            window: sender,
        }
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

    /// Searches the activity log; at most `limit` hits, newest first.
    pub async fn search_activity(
        &self,
        query: String,
        limit: u32,
    ) -> Result<ActivitySearch, CoreError> {
        let store = self.store.clone();
        let limit = limit.min(MAX_SEARCH_HITS);
        let hits = tokio::task::spawn_blocking(move || {
            store.read(|conn| activity::search(conn, &query, limit))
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
    }
}

fn card_id(id: &str) -> Result<CardId, CoreError> {
    id.parse()
        .map_err(|_| CoreError::not_found("approval card"))
}

fn project_id(id: &str) -> Result<ProjectId, CoreError> {
    id.parse().map_err(|_| CoreError::not_found("project"))
}

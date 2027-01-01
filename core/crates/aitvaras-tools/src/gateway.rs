use aitvaras_contain::{caught, supervised};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use aitvaras_model::{
    ConnectProblem, DefinitionHash, Grant, InvocationId, ProjectId, Provenance, Risk, StoredMark,
    Tool, ToolDefinition, Trigger,
};
use aitvaras_policy::{CallResult, CallReview, Engine, ReviewVerdict, StopReason, ToolCall};
use aitvaras_store::mcp::{self, McpServerRecord};
use aitvaras_store::ops::active_grants;
use aitvaras_store::{Change, Store, StoreError};
use rmcp::model::{CallToolResult, ContentBlock, Tool as McpTool};
use rmcp::{Peer, RoleServer, serve_server};
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::launch::{self, GivenUp, Launch, LaunchContext, LaunchRegistration, Launches};
use crate::oauth::{self, Prompt, SignInError, SignInOffer, SignInState, SignIns};
use crate::own::AitvarasTool;
use crate::secrets::McpSecrets;
use crate::session::Session;
use crate::socket::{self, BoundSocket};
use crate::title::SetTitle;
use crate::tool::{UpstreamTool, definition, exposed, with_note};
use crate::upstream::{self, Key, Timeouts, Upstream, UpstreamError, Upstreams, answered};

#[derive(Debug, thiserror::Error)]
pub enum GatewayError {
    #[error("no randomness for a launch token: {0}")]
    Random(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// How often it looks whether the secret store has opened, while a removed
/// server's tokens are still in it.
const RETRY_FORGET: std::time::Duration = std::time::Duration::from_secs(5);

/// The MCP gateway of one peer. Create it inside a Tokio runtime; dropping
/// it stops its background work and ends every session.
pub struct Gateway {
    inner: Arc<Inner>,
}

impl fmt::Debug for Gateway {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gateway").finish_non_exhaustive()
    }
}

pub(crate) struct Inner {
    store: Store,
    engine: Arc<Engine>,
    secrets: Arc<dyn McpSecrets>,
    launches: Arc<Launches>,
    upstreams: Upstreams,
    sign_ins: Arc<SignIns>,
    /// The removed servers whose tokens are gone.
    forgotten: tokio::sync::Mutex<HashSet<Uuid>>,
    changes: upstream::ChangeSender,
    sessions: Mutex<HashMap<u64, Peer<RoleServer>>>,
    next_session: AtomicU64,
    /// The definition hash each tool's grants were last checked against.
    retired: Mutex<HashMap<(ProjectId, String), DefinitionHash>>,
    shutdown: CancellationToken,
    /// Aitvaras's own tools, in the order they were added.
    own: Mutex<Vec<Arc<dyn AitvarasTool>>>,
    /// The ports that some launch's command has.
    taken: crate::ports::Taken,
}

/// Why a tool can't be called now.
pub(crate) struct NoEntry {
    text: String,
    /// The server may have written it.
    servers: bool,
}

impl NoEntry {
    fn ours(text: String) -> Self {
        NoEntry {
            text,
            servers: false,
        }
    }
}

/// How long a server may take to say whether it has a sign-in.
pub const ASK_WITHIN: Duration = Duration::from_secs(20);

/// One tool the gateway offers a launch right now.
pub(crate) struct Entry {
    pub(crate) server: uuid::Uuid,
    pub(crate) definition: ToolDefinition,
    pub(crate) exposed: McpTool,
    pub(crate) upstream_name: String,
    pub(crate) upstream: Arc<Upstream>,
}

impl Gateway {
    pub fn new(store: Store, engine: Arc<Engine>, secrets: Arc<dyn McpSecrets>) -> Self {
        Self::with_timeouts(store, engine, secrets, Timeouts::default())
    }

    /// [`Gateway::new`] with other timeouts for the user's servers.
    pub fn with_timeouts(
        store: Store,
        engine: Arc<Engine>,
        secrets: Arc<dyn McpSecrets>,
        timeouts: Timeouts,
    ) -> Self {
        Self::build(store, engine, secrets, timeouts, oauth::WINDOW)
    }

    /// [`Gateway::new`] with another window for sign-ins, for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn with_sign_in_window(
        store: Store,
        engine: Arc<Engine>,
        secrets: Arc<dyn McpSecrets>,
        window: std::time::Duration,
    ) -> Self {
        Self::build(store, engine, secrets, Timeouts::default(), window)
    }

    fn build(
        store: Store,
        engine: Arc<Engine>,
        secrets: Arc<dyn McpSecrets>,
        timeouts: Timeouts,
        window: std::time::Duration,
    ) -> Self {
        let sign_ins = SignIns::new(secrets.clone(), window);
        let (changes, upstream_changes) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            store: store.clone(),
            engine,
            secrets,
            launches: Arc::new(Launches::default()),
            upstreams: Upstreams::new(timeouts, sign_ins.clone()),
            sign_ins,
            forgotten: tokio::sync::Mutex::default(),
            changes,
            sessions: Mutex::new(HashMap::new()),
            next_session: AtomicU64::new(0),
            retired: Mutex::new(HashMap::new()),
            shutdown: CancellationToken::new(),
            own: Mutex::new(Vec::new()),
            taken: crate::ports::Taken::default(),
        });
        tokio::spawn(watch_upstreams(Arc::downgrade(&inner), upstream_changes));
        let weak = Arc::downgrade(&inner);
        tokio::spawn(supervised(move || watch_sign_ins(weak.clone())));
        let weak = Arc::downgrade(&inner);
        tokio::spawn(supervised(move || {
            watch_settings(weak.clone(), store.subscribe())
        }));
        Self { inner }
    }

    /// Offers one of Aitvaras's own tools from now on.
    pub fn add_tool(&self, tool: Arc<dyn AitvarasTool>) {
        self.inner.lock_own().push(tool);
    }

    /// A token for one CLI launch. Keep the registration for as long as the
    /// CLI runs.
    pub fn register_launch(
        &self,
        context: LaunchContext,
    ) -> Result<LaunchRegistration, GatewayError> {
        self.inner
            .launches
            .register(context)
            .map_err(|error| GatewayError::Random(error.to_string()))
    }

    /// Binds the socket in `dir` and serves connections until the returned
    /// server or the gateway drops.
    pub fn serve(&self, dir: &Path) -> Result<GatewayServer, GatewayError> {
        Ok(self.listen(socket::bind(dir)?, None))
    }

    /// Registers one launch and serves it on a socket of its own in `dir`,
    /// where only its token is accepted: another launch's token is refused,
    /// so a process that reaches this socket can act only as this launch.
    pub fn open_launch(
        &self,
        dir: &Path,
        context: LaunchContext,
    ) -> Result<LaunchConnection, GatewayError> {
        let registration = self.register_launch(context)?;
        let server = self.listen(socket::bind_launch(dir)?, Some(registration.key()));
        Ok(LaunchConnection {
            registration,
            server,
        })
    }

    /// Discover a user-approved server's current tools while it is still
    /// turned off for agents. The caller must authorize the connection.
    pub async fn check_server(
        &self,
        record: &McpServerRecord,
        folder: &Path,
    ) -> Result<Vec<(String, StoredMark)>, crate::upstream::UpstreamError> {
        let tools = self
            .inner
            .upstreams
            .probe(record, folder, self.inner.secrets.as_ref())
            .await?;
        Ok(tools
            .iter()
            .map(|tool| {
                let definition = definition(&record.definition.name, tool, None);
                (
                    tool.name.to_string(),
                    StoredMark {
                        risk: definition.risk,
                        definition_hash: definition.hash(),
                    },
                )
            })
            .collect())
    }

    /// Whether a server has a sign-in in the browser, asked for at most
    /// [`ASK_WITHIN`]. The caller must authorize the connection.
    pub async fn sign_in_offer(&self, record: &McpServerRecord, folder: &Path) -> SignInOffer {
        // What is saved counts whatever the server says right now.
        if self.inner.sign_ins.has_saved(record) {
            return SignInOffer::Yes;
        }
        let known = self.sign_ins().borrow().get(&record.id).cloned();
        if let Some(SignInState::SignedIn | SignInState::Waiting(_)) = known {
            return SignInOffer::Yes;
        }
        if self.inner.sign_ins.found_none(record) {
            return SignInOffer::No;
        }
        let asked = async {
            // Its refusal can name where the sign-in is.
            let reached = match self.check_server(record, folder).await {
                Ok(_) => true,
                Err(error) => match error.problem() {
                    ConnectProblem::Status(status) => {
                        (400..500).contains(&status) && status != 408 && status != 429
                    }
                    ConnectProblem::SignInNeeded
                    | ConnectProblem::KeyRefused
                    | ConnectProblem::Protocol
                    | ConnectProblem::TooManyTools
                    | ConnectProblem::ToolListTooLong => true,
                    _ => false,
                },
            };
            match self.inner.sign_ins.offer(record).await {
                SignInOffer::No if !reached => SignInOffer::Unknown,
                offer => offer,
            }
        };
        tokio::time::timeout(ASK_WITHIN, asked)
            .await
            .unwrap_or(SignInOffer::Unknown)
    }

    /// Starts a browser sign-in to one of the user's servers and waits for
    /// its answer in the background. The caller must have the user's OK, and
    /// opens the prompt's page only when the user taps.
    pub async fn sign_in(&self, record: &McpServerRecord) -> Result<Prompt, SignInError> {
        self.inner.sign_ins.begin(record).await
    }

    /// Ends a sign-in the user no longer waits for.
    pub fn cancel_sign_in(&self, server: Uuid) {
        self.inner.sign_ins.cancel(server);
    }

    /// Forgets a server's sign-in on this device.
    pub async fn sign_out(&self, server: Uuid) -> Result<(), SignInError> {
        self.inner.sign_ins.forget(server).await
    }

    /// Drops the keys and sign-ins of removed servers now, instead of with the
    /// next change. Those in a closed secret store go once it opens.
    pub async fn forget_removed(&self) {
        self.inner.forget_removed().await;
    }

    /// Each server's sign-in, as far as this run knows.
    pub fn sign_ins(&self) -> tokio::sync::watch::Receiver<HashMap<Uuid, SignInState>> {
        self.inner.sign_ins.watch()
    }

    /// Stops the user's servers and every session. Nothing runs after it.
    pub fn stop(&self) {
        self.inner.shutdown.cancel();
        self.inner.sign_ins.stop();
        self.inner.upstreams.retain(&[]);
    }

    /// Serves a bound socket, for every launch or only the one with `only`.
    fn listen(&self, bound: BoundSocket, only: Option<launch::Key>) -> GatewayServer {
        let BoundSocket {
            listener,
            path,
            uid,
            inode,
        } = bound;
        let inner = Arc::downgrade(&self.inner);
        let shutdown = self.inner.shutdown.clone();
        let task = tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    accepted = listener.accept() => accepted,
                    () = shutdown.cancelled() => return,
                };
                let Ok((stream, _)) = accepted else {
                    continue;
                };
                // Only this user's processes; the 0600 socket already says
                // so, this checks it again.
                if stream.peer_cred().map(|cred| cred.uid()).ok() != Some(uid) {
                    continue;
                }
                let Some(inner) = inner.upgrade() else {
                    return;
                };
                tokio::spawn(Inner::connection(inner, stream, only));
            }
        });
        GatewayServer { path, inode, task }
    }

    /// Serves one connection that starts with the helper's handshake, as if
    /// it came through the socket. For tests and in-process agents. The
    /// future runs until the session ends.
    pub fn serve_stream<S>(&self, stream: S) -> impl Future<Output = ()> + Send + 'static
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        Inner::connection(self.inner.clone(), stream, None)
    }

    /// Tells every session that the tool lists may have changed.
    pub async fn refresh(&self) {
        self.inner.refresh().await;
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.inner.shutdown.cancel();
        self.inner.sign_ins.stop();
    }
}

/// One launch's token and socket. Keep it for as long as the CLI runs;
/// dropping it ends both.
#[derive(Debug)]
pub struct LaunchConnection {
    registration: LaunchRegistration,
    server: GatewayServer,
}

impl LaunchConnection {
    pub fn registration(&self) -> &LaunchRegistration {
        &self.registration
    }

    /// [`LaunchRegistration::end`].
    pub async fn end(&self) {
        self.registration.end().await;
    }

    /// The socket path, for the helper's `--socket` argument.
    pub fn socket(&self) -> &Path {
        self.server.path()
    }
}

/// The socket while it's served. Dropping it stops accepting connections;
/// open sessions keep running until their launch ends.
#[derive(Debug)]
pub struct GatewayServer {
    path: PathBuf,
    /// The socket file's (device, inode), so dropping removes only this
    /// server's file, not a newer one at the same path.
    inode: (u64, u64),
    task: JoinHandle<()>,
}

impl GatewayServer {
    /// The socket path, for the helper's `--socket` argument.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for GatewayServer {
    fn drop(&mut self) {
        self.task.abort();
        if socket::file_id(&self.path).ok() == Some(self.inode) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl Inner {
    async fn connection<S>(self: Arc<Self>, mut stream: S, only: Option<launch::Key>)
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        // Nothing is sent back before a valid token.
        let Some(token) = socket::read_handshake(&mut stream).await else {
            return;
        };
        let Some(launch) = self.launches.resolve(&token) else {
            return;
        };
        if only.is_some_and(|key| key != launch::key(&token)) {
            return;
        }
        drop(token);
        if launch.ended.is_cancelled() {
            return;
        }
        // The library ends the calls only some seconds after the connection.
        let gone = CancellationToken::new();
        let session = Session::new(self.clone(), launch.clone(), gone.clone());
        let stream = socket::Watched::new(stream, gone);
        let Ok(running) = serve_server(session, stream).await else {
            return;
        };
        let id = self.next_session.fetch_add(1, Ordering::Relaxed);
        self.lock_sessions().insert(id, running.peer().clone());
        let stop = running.cancellation_token();
        let waiting = running.waiting();
        tokio::pin!(waiting);
        tokio::select! {
            _ = &mut waiting => {}
            () = launch.ended.cancelled() => stop.cancel(),
            () = self.shutdown.cancelled() => stop.cancel(),
        }
        self.lock_sessions().remove(&id);
    }

    fn lock_own(&self) -> std::sync::MutexGuard<'_, Vec<Arc<dyn AitvarasTool>>> {
        self.own
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Aitvaras's own tools for this launch.
    pub(crate) fn own_tools(&self, launch: &Launch) -> Vec<Arc<dyn Tool>> {
        let tools = self.lock_own().clone();
        tools
            .iter()
            .filter_map(|tool| tool.for_launch(&launch.context))
            .collect()
    }

    /// Runs one of Aitvaras's own tools through the policy.
    pub(crate) async fn call_own(
        &self,
        launch: &Launch,
        tool: Arc<dyn Tool>,
        arguments: Option<Map<String, Value>>,
        cancelled: GivenUp,
    ) -> CallToolResult {
        let input = Value::Object(arguments.unwrap_or_default());
        let id = InvocationId::new(self.store.ids().as_ref());
        match self
            .invoke_with_id(id, launch, launch.calls(), tool.clone(), input, cancelled)
            .await
        {
            Ok(CallResult::Succeeded(output)) => {
                let effects = tool.take_memory_effects();
                let mut summary = output.summary;
                if !effects.is_empty()
                    && let Ok(Value::Object(mut answer)) = serde_json::from_str(&summary)
                {
                    let approved = self
                        .read(move |store| {
                            store.read(|conn| {
                                aitvaras_store::approvals::by_invocation(conn, id).map(|card| {
                                    card.is_some_and(|card| {
                                        matches!(
                                            card.state,
                                            aitvaras_model::CardState::Approved { .. }
                                        )
                                    })
                                })
                            })
                        })
                        .await
                        .unwrap_or(false);
                    launch.keep_memory_receipt(
                        id,
                        aitvaras_model::MemoryReceipt {
                            tool: tool.definition().name.clone(),
                            effects,
                            approved,
                        },
                    );
                    answer.insert("receipt".into(), Value::String(id.to_string()));
                    summary = Value::Object(answer).to_string();
                }
                CallToolResult::success(vec![ContentBlock::text(summary)])
            }
            Ok(other) => CallToolResult::error(vec![ContentBlock::text(other.message_for_agent())]),
            Err(error) => CallToolResult::error(vec![ContentBlock::text(format!(
                "Aitvaras couldn't run this tool: {error}"
            ))]),
        }
    }

    fn lock_sessions(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Peer<RoleServer>>> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Store) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || f(&store))
            .await
            .map_err(|_| StoreError::Closed)?
    }

    /// Whether the chat has web access (D36) now.
    pub(crate) async fn web_access(&self, chat: Option<aitvaras_model::ChatId>) -> bool {
        self.read(move |store| Ok(crate::network::web_access(store, chat)))
            .await
            .unwrap_or(false)
    }

    async fn servers_in(&self, project: Option<ProjectId>) -> Vec<McpServerRecord> {
        let Some(project) = project else {
            return Vec::new();
        };
        self.read(move |s| {
            let device = s.device_hex();
            s.read(|c| {
                Ok(mcp::servers_in_project(c, project)?
                    .into_iter()
                    .filter(|server| {
                        server
                            .runs_on_device
                            .as_ref()
                            .is_none_or(|owner| *owner == device)
                    })
                    .collect())
            })
        })
        .await
        .unwrap_or_default()
    }

    /// The user's marks. An error isn't an empty list: without the marks,
    /// the server's own hints would decide, so its tools are left out.
    async fn marks(&self, server: Uuid) -> Result<HashMap<String, StoredMark>, StoreError> {
        self.read(move |s| s.read(|c| mcp::tool_marks(c, server)))
            .await
            .map(|marks| marks.into_iter().collect())
    }

    /// Every tool this launch can call now: the tools of the servers that
    /// are on in its project. A server that can't start is left out.
    pub(crate) async fn catalog(&self, launch: &Launch) -> Vec<Entry> {
        let servers = self.servers_in(launch.context.project).await;
        // Side by side: a slow server delays only its own tools.
        let lists = futures::future::join_all(servers.iter().map(|record| async move {
            let upstream = self.upstream(record, &launch.context).await.ok()?;
            self.entries(record, upstream, launch.context.project)
                .await
                .ok()
        }))
        .await;
        lists.into_iter().flatten().flatten().collect()
    }

    /// Whether the launch's project has a server of this name.
    pub(crate) async fn has_server(&self, launch: &Launch, name: &str) -> bool {
        let servers = self.servers_in(launch.context.project).await;
        servers.iter().any(|record| record.definition.name == name)
    }

    /// The tool `name` (`<server>__<tool>`) if this launch can call it now.
    pub(crate) async fn entry(&self, launch: &Launch, name: &str) -> Result<Entry, NoEntry> {
        let unknown = || {
            NoEntry::ours(format!(
                "No tool named {name:?}. Use {} to see the current tools.",
                crate::FIND_TOOLS
            ))
        };
        let (server, tool) = name.split_once("__").ok_or_else(unknown)?;
        let record = self
            .servers_in(launch.context.project)
            .await
            .into_iter()
            .find(|r| r.definition.name == server)
            .ok_or_else(unknown)?;
        let upstream = self
            .upstream(&record, &launch.context)
            .await
            // Listed while it waits to start again, but nothing to ask the
            // user about.
            .and_then(|upstream| match upstream.has_ended() {
                true => Err(UpstreamError::Closed),
                false => Ok(upstream),
            })
            .map_err(|error| NoEntry {
                text: format!("The server {server:?} isn't available: {error}"),
                servers: error.is_the_servers(),
            })?;
        self.entries(&record, upstream, launch.context.project)
            .await
            .map_err(|_| {
                NoEntry::ours(format!(
                    "The tools of {server:?} can't be checked right now."
                ))
            })?
            .into_iter()
            .find(|entry| entry.upstream_name == tool)
            .ok_or_else(unknown)
    }

    async fn upstream(
        &self,
        record: &McpServerRecord,
        context: &LaunchContext,
    ) -> Result<Arc<Upstream>, UpstreamError> {
        self.upstreams
            .get(record, &context.cwd, self.secrets.as_ref(), &self.changes)
            .await
    }

    async fn entries(
        &self,
        record: &McpServerRecord,
        upstream: Arc<Upstream>,
        project: Option<ProjectId>,
    ) -> Result<Vec<Entry>, StoreError> {
        let marks = self.marks(record.id).await?;
        let entries: Vec<Entry> = upstream
            .tools()
            .iter()
            .map(|tool| {
                let mark = marks.get(tool.name.as_ref());
                let mut definition = definition(&record.definition.name, tool, mark);
                if record.reviewed_definition
                    && mark.is_none_or(|mark| mark.definition_hash != definition.hash())
                {
                    definition.risk = aitvaras_model::Risk::Confirmable;
                    definition.always_asks = true;
                }
                Entry {
                    server: record.id,
                    exposed: exposed(&definition, tool),
                    definition,
                    upstream_name: tool.name.to_string(),
                    upstream: upstream.clone(),
                }
            })
            .collect();
        if let Some(project) = project {
            self.retire_stale_grants(project, &entries).await;
        }
        Ok(entries)
    }

    /// A tool the server changed loses its grants for the old definition
    /// in this project (#53). Only this project: the same server can define
    /// a tool differently in another project's folder. So does one of an
    /// earlier server with this name. Checked once per
    /// project, tool and definition.
    async fn retire_stale_grants(&self, project: ProjectId, entries: &[Entry]) {
        let changed: Vec<(String, DefinitionHash)> = {
            let retired = self.lock_retired();
            entries
                .iter()
                .map(|e| {
                    let grants = e.definition.hash().within(&e.server.to_string());
                    (e.definition.name.clone(), grants)
                })
                .filter(|(name, hash)| retired.get(&(project, name.clone())) != Some(hash))
                .collect()
        };
        if changed.is_empty() {
            return;
        }
        let to_write = changed.clone();
        let written = self
            .store
            .write(move |ctx| {
                let stale: Vec<Grant> = active_grants(ctx.conn())?
                    .into_iter()
                    .filter(|grant| {
                        grant.project == project
                            && to_write.iter().any(|(name, hash)| {
                                &grant.tool == name && &grant.definition_hash != hash
                            })
                    })
                    .collect();
                for grant in &stale {
                    ctx.set_grant(grant, false)?;
                }
                Ok(())
            })
            .await;
        if written.is_ok() {
            let mut retired = self.lock_retired();
            retired.extend(
                changed
                    .into_iter()
                    .map(|(name, hash)| ((project, name), hash)),
            );
        }
    }

    fn lock_retired(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<(ProjectId, String), DefinitionHash>> {
        self.retired
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Runs one call through the policy. Stopping the call (the agent
    /// cancels it, the launch ends) before it runs counts as stopped, and
    /// the activity log says so.
    pub(crate) async fn call(
        &self,
        launch: &Launch,
        name: &str,
        arguments: Option<Map<String, Value>>,
        cancelled: GivenUp,
    ) -> CallToolResult {
        // Before the server starts, which takes a while: a stop meanwhile is
        // this call's, also when the next turn began.
        let calls = launch.calls();
        let entry = match self.entry(launch, name).await {
            Ok(entry) => entry,
            Err(none) => {
                let result = CallToolResult::error(vec![ContentBlock::text(none.text)]);
                return if none.servers {
                    with_note(result)
                } else {
                    result
                };
            }
        };
        let mut definition = entry.definition.clone();
        if launch.context.server_changes_ask && definition.risk == Risk::ReversibleWrite {
            // The hash doesn't cover the level, so grants still fit.
            definition.risk = Risk::Confirmable;
        }
        let tool = Arc::new(UpstreamTool::new(
            definition,
            entry.server,
            entry.upstream_name.clone(),
            entry.upstream.clone(),
        ));
        let input = arguments.map(Value::Object).unwrap_or(Value::Null);
        let as_tool: Arc<dyn Tool> = tool.clone();
        let result = self.invoke(launch, calls, as_tool, input, cancelled).await;
        match result {
            // What the server wrote, its errors too, goes back as it sent it,
            // behind the note.
            Ok(CallResult::Succeeded(output)) => {
                with_note(tool.take_result().unwrap_or_else(|| {
                    CallToolResult::success(vec![ContentBlock::text(output.summary)])
                }))
            }
            Ok(failed @ CallResult::Failed(_)) => match tool.take_result() {
                Some(result) => with_note(result),
                None => CallToolResult::error(vec![ContentBlock::text(failed.message_for_agent())]),
            },
            Ok(other) => CallToolResult::error(vec![ContentBlock::text(other.message_for_agent())]),
            Err(error) => CallToolResult::error(vec![ContentBlock::text(format!(
                "Aitvaras couldn't run this tool: {error}"
            ))]),
        }
    }

    /// What a launch's commands get their ports from.
    pub(crate) fn ports(&self, launch: &Launch) -> crate::ports::Ports {
        crate::ports::Ports {
            taken: self.taken.clone(),
            runs: launch.runs.clone(),
            store: self.store.clone(),
            ended: launch.ended.clone(),
            chat: launch.context.chat,
        }
    }

    /// The agent ends one of its own servers (D31).
    pub(crate) async fn stop_server(
        &self,
        launch: &Launch,
        stop: crate::ports::StopServer,
    ) -> Result<(), String> {
        let state = launch.context.state.borrow().clone();
        let call = ToolCall {
            tool: stop.definition().name.clone(),
            input: Value::Null,
            project: launch.context.project,
            provenance: Provenance {
                chat: launch.context.chat,
                agent: Some(launch.context.agent.clone()),
                input: state.turn,
                device: None,
                trigger: Trigger::Agent,
            },
            chat_mode: true,
            mode: state.mode,
        };
        let id = InvocationId::new(self.store.ids().as_ref());
        let stop = Arc::new(stop);
        match self.engine.invoke_scoped_write(id, stop, call).await {
            Ok(CallResult::Succeeded(_)) => Ok(()),
            Ok(other) => Err(other.message_for_agent()),
            Err(error) => Err(error.to_string()),
        }
    }

    pub(crate) async fn set_title(
        &self,
        launch: &Launch,
        input: Value,
        cancelled: GivenUp,
    ) -> CallToolResult {
        let state = launch.context.state.borrow().clone();
        let (Some(chat), Some(input_id)) =
            (launch.context.chat, launch.context.title_input.as_ref())
        else {
            return CallToolResult::error(vec![ContentBlock::text(
                "There is no user turn that can set the title.",
            )]);
        };
        if state.turn.as_ref() != Some(input_id) {
            return CallToolResult::error(vec![ContentBlock::text(
                "This turn can no longer change the chat's title.",
            )]);
        }
        let calls = launch.calls();
        let tool = Arc::new(SetTitle::new(
            self.store.clone(),
            chat,
            input_id.clone(),
            calls.clone(),
            cancelled.clone(),
            launch.ended.clone(),
        ));
        let call = ToolCall {
            tool: tool.definition().name.clone(),
            input,
            project: launch.context.project,
            provenance: Provenance {
                chat: Some(chat),
                agent: Some(launch.context.agent.clone()),
                input: Some(input_id.clone()),
                device: None,
                trigger: Trigger::Agent,
            },
            chat_mode: true,
            mode: state.mode,
        };
        let id = InvocationId::new(self.store.ids().as_ref());
        let result = tokio::select! {
            biased;
            () = cancelled.cancelled() => Ok(CallResult::Cancelled),
            () = calls.cancelled() => Ok(CallResult::Cancelled),
            () = launch.ended.cancelled() => Ok(CallResult::Cancelled),
            result = self.engine.invoke_scoped_write(id, tool, call) => result,
        };
        match result {
            Ok(CallResult::Succeeded(output)) => {
                CallToolResult::success(vec![ContentBlock::text(output.summary)])
            }
            Ok(result) => {
                CallToolResult::error(vec![ContentBlock::text(result.message_for_agent())])
            }
            Err(error) => CallToolResult::error(vec![ContentBlock::text(error.to_string())]),
        }
    }

    /// Runs one call of `tool` for `launch` through the policy engine,
    /// with the launch's provenance and the chat's current mode. Ends as
    /// cancelled when the agent cancels, the turn is stopped (`calls`,
    /// from [`Launch::calls`] when the call came in) or the launch ends.
    pub(crate) async fn invoke(
        &self,
        launch: &Launch,
        calls: CancellationToken,
        tool: Arc<dyn Tool>,
        input: Value,
        cancelled: GivenUp,
    ) -> Result<CallResult, aitvaras_policy::PolicyError> {
        let id = InvocationId::new(self.store.ids().as_ref());
        self.invoke_with_id(id, launch, calls, tool, input, cancelled)
            .await
    }

    async fn invoke_with_id(
        &self,
        id: InvocationId,
        launch: &Launch,
        calls: CancellationToken,
        tool: Arc<dyn Tool>,
        input: Value,
        cancelled: GivenUp,
    ) -> Result<CallResult, aitvaras_policy::PolicyError> {
        if calls.is_cancelled() || cancelled.is_cancelled() || launch.ended.is_cancelled() {
            return Ok(CallResult::Cancelled);
        }
        let fixed = tokio::select! {
            biased;
            () = cancelled.cancelled() => return Ok(CallResult::Cancelled),
            () = calls.cancelled() => return Ok(CallResult::Cancelled),
            () = launch.ended.cancelled() => return Ok(CallResult::Cancelled),
            fixed = tool.fixed(&input) => fixed,
        };
        let (tool, input) = match fixed {
            Ok(Some(fixed)) => (fixed.tool, fixed.input),
            Ok(None) => (tool, input),
            Err(error) => return Ok(CallResult::Failed(error.to_string())),
        };
        let state = launch.context.state.borrow().clone();
        let call = ToolCall {
            tool: tool.definition().name.clone(),
            input,
            project: launch.context.project,
            provenance: Provenance {
                chat: launch.context.chat,
                agent: Some(launch.context.agent.clone()),
                input: state.turn,
                device: None,
                trigger: Trigger::Agent,
            },
            chat_mode: true,
            mode: state.mode,
        };
        let screening = tool.screen(&call.input);
        if let aitvaras_model::Screening::Refused(reason) = screening {
            return Ok(CallResult::Failed(reason));
        }
        let invoke = async {
            if tool.stages_proposal() {
                return self.engine.invoke_scoped_write(id, tool, call).await;
            }
            // A change in Auto passes the reviewer first (D33), as an agent's
            // own tools do. In Full access the launch starts its review itself
            // and returns none, so nothing waits.
            let definition = tool.definition();
            let reviewer = launch
                .context
                .reviewer
                .as_ref()
                .filter(|_| {
                    !matches!(
                        screening,
                        aitvaras_model::Screening::Ordinary | aitvaras_model::Screening::Blocked(_)
                    )
                })
                .filter(|_| {
                    aitvaras_policy::reviews(call.mode, definition.risk, definition.always_asks)
                        // Full access: the reviewer looks without holding the
                        // call back, and warns (D33).
                        || aitvaras_policy::reviews(
                            aitvaras_model::Mode::Auto,
                            definition.risk,
                            definition.always_asks,
                        ) && call.mode == aitvaras_model::Mode::FullAccess
                })
                .and_then(|reviewer| (reviewer.0)(definition, &call))
                .or_else(|| {
                    // Nobody to judge it: the user does.
                    let reason = match &screening {
                        aitvaras_model::Screening::Suspicious
                            if matches!(
                                definition.name.as_str(),
                                aitvaras_model::GITHUB_POST_TOOL
                                    | aitvaras_model::GIT_PUSH_TOOL
                                    | aitvaras_model::SERVER_TOOL
                            ) =>
                        {
                            aitvaras_model::NO_REVIEWER
                        }
                        aitvaras_model::Screening::Suspicious => {
                            "This looks unusual, and no reviewer could check it."
                        }
                        aitvaras_model::Screening::Blocked(reason) => reason,
                        _ => return None,
                    };
                    (call.mode == aitvaras_model::Mode::Auto)
                        .then(|| Arc::new(NotReviewed(reason.to_owned())) as Arc<dyn CallReview>)
                });
            match reviewer {
                Some(reviewer) => self.engine.invoke_reviewed(id, tool, call, reviewer).await,
                None => self.engine.invoke_tool(id, tool, call).await,
            }
        };
        // A stop below ends the call by dropping it. Until then its card is
        // still pending, and an answer to it must not count (#337).
        let watch = self.engine.watch_stop(id, {
            let (cancelled, calls, ended) =
                (cancelled.clone(), calls.clone(), launch.ended.clone());
            Arc::new(move || {
                if calls.is_cancelled() || ended.is_cancelled() {
                    Some(StopReason::Stopped)
                } else {
                    cancelled.is_cancelled().then_some(StopReason::GivenUp)
                }
            })
        });
        let running = launch.running();
        let result = tokio::select! {
            biased;
            () = cancelled.cancelled() => Ok(CallResult::Cancelled),
            () = calls.cancelled() => Ok(CallResult::Cancelled),
            () = launch.ended.cancelled() => Ok(CallResult::Cancelled),
            result = invoke => result,
        };
        drop(running);
        // Only now: the call is dropped, and the engine knows it is gone.
        drop(watch);
        result
    }

    /// True: some removed servers' tokens wait for the secret store.
    async fn refresh(&self) -> bool {
        let live = self.read(|s| s.read(mcp::list_mcp_servers)).await;
        self.upstreams.retain(&live.unwrap_or_default());
        let waiting = self.forget_removed().await;
        self.notify_all().await;
        waiting
    }

    /// A removed server's keys and tokens go with it, however it was removed:
    /// here, by a proposal, or on another device, and also while the app was
    /// closed. True: some wait for the secret store to open.
    async fn forget_removed(&self) -> bool {
        let Ok(gone) = self.read(|s| s.read(mcp::deleted_mcp_servers)).await else {
            return false;
        };
        let mut forgotten = self.forgotten.lock().await;
        forgotten.retain(|server| gone.iter().any(|(id, _)| id == server));
        let mut waiting = false;
        for (server, names) in gone {
            if forgotten.contains(&server) {
                continue;
            }
            let mut result = self.sign_ins.forget(server).await;
            if result.is_ok() {
                result = self.forget_keys(server, names).await;
            }
            match result {
                Ok(()) => {
                    forgotten.insert(server);
                }
                Err(SignInError::Locked) => waiting = true,
                // A store that refuses is asked again with the next change or
                // start: each try can be a question to the user.
                Err(_) => {}
            }
        }
        waiting
    }

    async fn forget_keys(&self, server: Uuid, names: Vec<String>) -> Result<(), SignInError> {
        let secrets = self.secrets.clone();
        // The Mac's Keychain can take a moment.
        tokio::task::spawn_blocking(move || {
            // All of them, whatever one says.
            let kept = names
                .iter()
                .filter(|name| secrets.forget(server, name).is_err())
                .count();
            match kept {
                0 => Ok(()),
                _ if secrets.locked() => Err(SignInError::Locked),
                _ => Err(SignInError::NotSaved),
            }
        })
        .await
        .map_err(|_| SignInError::NotSaved)?
    }

    async fn notify_all(&self) {
        let peers: Vec<Peer<RoleServer>> = self.lock_sessions().values().cloned().collect();
        for peer in peers {
            // Clients that ignore it use `find_tools`.
            let told = peer.notify_tool_list_changed();
            let _ = answered(told, || peer.is_transport_closed()).await;
        }
    }
}

/// Stands in for the reviewer where a call must not run unseen and nobody
/// judges it: a block with this reason.
struct NotReviewed(String);

#[async_trait::async_trait]
impl CallReview for NotReviewed {
    async fn review(&self) -> ReviewVerdict {
        ReviewVerdict::Block {
            reason: self.0.clone(),
        }
    }
}

/// A server said its tools changed: fetch them and tell the sessions.
async fn watch_upstreams(inner: Weak<Inner>, mut changes: mpsc::UnboundedReceiver<Key>) {
    while let Some(key) = changes.recv().await {
        let Some(inner) = inner.upgrade() else {
            return;
        };
        // One server's trouble must not end this for the others.
        let _ = caught(async {
            if let Some(upstream) = inner.upstreams.find(&key).await {
                let _ = upstream.refetch().await;
            }
            inner.notify_all().await;
        })
        .await;
    }
}

/// The user signed in to a server: its tools reach the running sessions.
async fn watch_sign_ins(inner: Weak<Inner>) {
    let (mut states, shutdown) = match inner.upgrade() {
        Some(inner) => (inner.sign_ins.watch(), inner.shutdown.clone()),
        None => return,
    };
    let mut before = HashSet::new();
    loop {
        let changed = tokio::select! {
            changed = states.changed() => changed,
            () = shutdown.cancelled() => return,
        };
        if changed.is_err() {
            return;
        }
        let now: HashSet<Uuid> = states
            .borrow_and_update()
            .iter()
            .filter(|(_, state)| **state == SignInState::SignedIn)
            .map(|(server, _)| *server)
            .collect();
        let new = !now.is_subset(&before);
        before = now;
        if new {
            let Some(inner) = inner.upgrade() else {
                return;
            };
            inner.notify_all().await;
        }
    }
}

/// Servers, switches, marks or projects changed: stop what's gone and tell
/// the sessions.
async fn watch_settings(inner: Weak<Inner>, mut changes: broadcast::Receiver<Change>) {
    let shutdown = match inner.upgrade() {
        Some(inner) => inner.shutdown.clone(),
        None => return,
    };
    // At once, for what was removed while the app was closed.
    let mut waiting = true;
    let mut retry = tokio::time::interval(RETRY_FORGET);
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let change = tokio::select! {
            change = changes.recv() => change,
            _ = retry.tick(), if waiting => {
                let Some(inner) = inner.upgrade() else {
                    return;
                };
                waiting = inner.forget_removed().await;
                continue;
            }
            () = shutdown.cancelled() => return,
        };
        let relevant = match change {
            Ok(change) => matches!(change, Change::McpServers | Change::Projects),
            Err(broadcast::error::RecvError::Lagged(_)) => true,
            Err(broadcast::error::RecvError::Closed) => return,
        };
        if !relevant {
            continue;
        }
        let Some(inner) = inner.upgrade() else {
            return;
        };
        waiting = inner.refresh().await;
        retry.reset();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use aitvaras_agents::launch::{LaunchSpec, Profile};
    use aitvaras_model::{
        ApprovalScope, CardState, Grant, McpServerDefinition, McpTransport, Mode, Risk,
    };
    use aitvaras_policy::{DecisionError, ToolRegistry};
    use aitvaras_store::ops::has_grant;
    use aitvaras_store::{StoreConfig, approvals};
    use aitvaras_testkit::{FakeTool, ManualClock, RecordingNotifier, SequentialIds};
    use rmcp::ServiceExt;
    use rmcp::model::CallToolRequestParams;
    use tokio::sync::watch;

    use super::*;
    use crate::{CALL_TOOL, CallState, FIND_TOOLS, MemorySecrets};

    /// A launch's session is closed a moment after the launch ends. Here
    /// nothing closes it, so every request arrives in that moment.
    #[tokio::test]
    async fn an_ended_launchs_open_session_starts_no_server() {
        let dir = tempfile::tempdir().unwrap();
        let workdir = tempfile::tempdir().unwrap();
        let store = Store::open(StoreConfig {
            path: dir.path().join("aitvaras.db"),
            clock: ManualClock::new(),
            ids: SequentialIds::new(),
            readers: 2,
        })
        .unwrap();
        let project = store.write(|ctx| ctx.create_project("P")).await.unwrap().id;
        // Leaves a file in the launch's folder when it starts, then exits.
        let server = McpServerDefinition {
            name: "marker".into(),
            transport: McpTransport::Stdio {
                command: "/bin/sh".into(),
                args: vec!["-c".into(), "echo > started".into()],
                env: vec![],
            },
            runs_locally_only: false,
        };
        store
            .write(move |ctx| ctx.put_mcp_server(None, &server, true))
            .await
            .unwrap();
        let engine = Engine::new(store.clone(), ToolRegistry::new(), RecordingNotifier::new());
        let gateway = Gateway::new(store, engine, Arc::new(MemorySecrets::new()));
        let started = workdir.path().join("started");

        let connect = async || {
            let (_, state) = watch::channel(CallState {
                mode: Mode::FullAccess,
                turn: Some("turn-1".into()),
            });
            let spec = LaunchSpec::new(workdir.path(), Profile::default_home("default"));
            let registration = gateway
                .register_launch(LaunchContext::new(
                    &spec,
                    "claude",
                    None,
                    Some(project),
                    state,
                ))
                .unwrap();
            let launch = gateway
                .inner
                .launches
                .resolve(registration.token().expose())
                .unwrap();
            let (ours, theirs) = tokio::io::duplex(1 << 16);
            let session = Session::new(gateway.inner.clone(), launch, CancellationToken::new());
            let (client, server) = tokio::join!(().serve(ours), serve_server(session, theirs));
            (registration, client.unwrap(), server.unwrap())
        };

        let (registration, client, _server) = connect().await;
        drop(registration);
        assert!(client.list_tools(None).await.is_err());
        let mut wrapped = CallToolRequestParams::new(CALL_TOOL);
        wrapped.arguments = Some(Map::from_iter([("name".into(), "marker__any".into())]));
        for call in [
            CallToolRequestParams::new(FIND_TOOLS),
            CallToolRequestParams::new("marker__any"),
            wrapped,
        ] {
            let tool = call.name.clone();
            let refused = client.call_tool(call).await.unwrap();
            assert_eq!(refused.is_error, Some(true), "{tool}");
        }
        assert!(!started.exists(), "a server started for an ended launch");

        // The same listing for a running launch does start it.
        let (_registration, client, _server) = connect().await;
        assert!(client.list_tools(None).await.is_ok());
        assert!(started.exists());
    }

    /// Each way a waiting call is stopped (the turn, the agent's own
    /// cancel, the launch's end) makes "Always allow" come too late, before
    /// the call has ended (#337). On one thread, with the answer decided on
    /// another while this one stands still, the call can't end in between.
    #[tokio::test]
    async fn an_approval_comes_too_late_after_each_kind_of_stop() {
        for stop in ["turn", "request", "connection", "launch"] {
            let dir = tempfile::tempdir().unwrap();
            let workdir = tempfile::tempdir().unwrap();
            let store = Store::open(StoreConfig {
                path: dir.path().join("aitvaras.db"),
                clock: ManualClock::new(),
                ids: SequentialIds::new(),
                readers: 2,
            })
            .unwrap();
            let project = store.write(|ctx| ctx.create_project("P")).await.unwrap().id;
            let engine = Engine::new(store.clone(), ToolRegistry::new(), RecordingNotifier::new());
            let gateway = Gateway::new(
                store.clone(),
                engine.clone(),
                Arc::new(MemorySecrets::new()),
            );
            let (_mode, state) = watch::channel(CallState {
                mode: Mode::Ask,
                turn: Some("turn-1".into()),
            });
            let spec = LaunchSpec::new(workdir.path(), Profile::default_home("default"));
            let registration = gateway
                .register_launch(LaunchContext::new(
                    &spec,
                    "claude",
                    None,
                    Some(project),
                    state,
                ))
                .unwrap();
            let launch = gateway
                .inner
                .launches
                .resolve(registration.token().expose())
                .unwrap();
            let tool = FakeTool::new("files.write", Risk::Confirmable);
            let (request, connection) = (CancellationToken::new(), CancellationToken::new());
            let call = {
                let (inner, launch) = (gateway.inner.clone(), launch.clone());
                let request = GivenUp::new(request.clone(), connection.clone());
                let tool: Arc<dyn Tool> = tool.clone();
                tokio::spawn(async move {
                    let calls = launch.calls();
                    inner
                        .invoke(&launch, calls, tool, Value::Null, request)
                        .await
                })
            };
            let card = loop {
                let mut changes = store.subscribe();
                if let Some(card) = store.read(approvals::pending).unwrap().pop() {
                    break card;
                }
                let _ = changes.recv().await;
            };

            match stop {
                "turn" => registration.stop_calls(),
                "request" => request.cancel(),
                "connection" => connection.cancel(),
                _ => drop(registration),
            }
            let answer = {
                let (engine, id) = (engine.clone(), card.id);
                std::thread::spawn(move || {
                    tokio::runtime::Builder::new_current_thread()
                        .build()
                        .unwrap()
                        .block_on(engine.approve(id, ApprovalScope::Project))
                })
                .join()
                .unwrap()
            };
            let ended = match stop {
                "request" | "connection" => CardState::Expired,
                _ => CardState::Cancelled,
            };
            assert!(
                matches!(&answer, Err(DecisionError::AlreadyDecided(state)) if *state == ended),
                "{stop}: {answer:?}"
            );
            let grant = Grant {
                project,
                tool: card.tool.clone(),
                definition_hash: card.definition_hash.clone(),
            };
            assert!(
                !store.read(move |c| has_grant(c, &grant)).unwrap(),
                "{stop}"
            );
            assert!(
                matches!(call.await.unwrap(), Ok(CallResult::Cancelled)),
                "{stop}"
            );
            assert_eq!(tool.runs(), 0, "{stop}");
        }
    }
}

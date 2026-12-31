//! The user's MCP servers as the gateway reaches them. A stdio server is
//! started by the gateway, once per server and project folder, with a
//! cleared environment: the basics plus the server's own settings, secrets
//! included. Nothing else from Aitvaras's environment reaches it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::time::{Duration, Instant};

use aitvaras_model::{
    ConnectProblem, MAX_SERVER_TOOLS, McpServerDefinition, McpTransport, SettingValue,
};
use aitvaras_sandbox::disclaim::{self, disclaim};
use aitvaras_store::mcp::McpServerRecord;
use futures::FutureExt as _;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, Implementation,
    PaginatedRequestParams, ProtocolVersion, Tool as McpTool,
};
use rmcp::service::{ClientInitializeError, NotificationContext, RunningService};
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::{StreamableHttpClientTransport, TokioChildProcess};
use rmcp::{ClientHandler, RoleClient, ServiceExt};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::MAX_TOOL_NAME;
use crate::oauth::{Account, SECRET, SignInError, SignIns, wants_sign_in};
use crate::problem::{Refusal, Sent, is_too_large, problem};
use crate::secrets::McpSecrets;
use crate::signed_in::ServerClient;

/// Variables a stdio server inherits from Aitvaras's own environment, as
/// for agent CLIs. Anything else, including API keys, is dropped.
const INHERITED: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "LANG", "TERM", "TZ",
];

/// How long a server may take for each step before the gateway gives up
/// on it. A server that stalls never holds up another server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    /// Starting and answering the handshake.
    pub start: Duration,
    /// Answering `tools/list` (all pages).
    pub list: Duration,
    /// How long a failed start is remembered: listings in that time get
    /// its error at once instead of starting the server again. A server that
    /// ended by itself this soon after its start waits as long.
    pub retry: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            start: Duration::from_secs(30),
            list: Duration::from_secs(30),
            retry: Duration::from_secs(30),
        }
    }
}

/// The most tool-list pages read from one server: enough for one tool each,
/// so only a list of empty pages gets there.
const MAX_PAGES: usize = MAX_SERVER_TOOLS;

/// The most a server's whole list may hold, in bytes as JSON: 16 KB for each
/// of the most tools, several times what a wordy one takes.
const MAX_LIST_BYTES: usize = 16 * 1024 * MAX_SERVER_TOOLS;

/// Which running server: one per server and project folder.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub(crate) server: Uuid,
    pub(crate) cwd: PathBuf,
}

/// Sent when a server says its tools changed.
pub(crate) type ChangeSender = mpsc::UnboundedSender<Key>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UpstreamError {
    #[error("the HTTP server address or headers aren't valid")]
    InvalidHttp,
    #[error("the setting {0:?} needs its secret, which isn't entered yet")]
    MissingSecret(String),
    #[error(
        "this device's saved keys aren't open yet: open Add device in Settings and choose Try Again"
    )]
    SecretsLocked,
    /// For the agent too, so it says what to do and what not.
    #[error(
        "the user has to sign in to it first. Aitvaras shows them how: tell them, don't ask \
         for a key or send them to a terminal, and try again once they have"
    )]
    SignIn,
    /// A web server didn't connect or list its tools.
    #[error("{0}")]
    Connect(ConnectProblem),
    #[error("the user signed in to it again while this call waited: try it again")]
    Renewed,
    #[error("the server couldn't start: {0}")]
    Start(String),
    #[error("the server didn't answer in time")]
    Timeout,
    #[error("the server stopped")]
    Closed,
    #[error("{0}")]
    Call(String),
}

impl UpstreamError {
    /// Whether the text may be the server's own, not Aitvaras's.
    pub(crate) fn is_the_servers(&self) -> bool {
        matches!(self, UpstreamError::Start(_) | UpstreamError::Call(_))
    }

    /// The same for the user: no text of the server, whatever failed.
    pub fn problem(&self) -> ConnectProblem {
        match self {
            UpstreamError::InvalidHttp => ConnectProblem::Address,
            UpstreamError::MissingSecret(_) => ConnectProblem::KeyMissing,
            UpstreamError::SecretsLocked => ConnectProblem::SecretsLocked,
            UpstreamError::SignIn => ConnectProblem::SignInNeeded,
            UpstreamError::Connect(problem) => problem.clone(),
            UpstreamError::Renewed => ConnectProblem::SignInChanged,
            UpstreamError::Start(_) => ConnectProblem::Start,
            UpstreamError::Timeout => ConnectProblem::Timeout,
            UpstreamError::Closed => ConnectProblem::Stopped,
            UpstreamError::Call(_) => ConnectProblem::Error,
        }
    }
}

/// One running server.
pub(crate) struct Upstream {
    server: Uuid,
    pub(crate) name: String,
    definition: McpServerDefinition,
    /// SHA-256 over the secret values it was started with: a rotated
    /// secret starts the server again.
    secrets: [u8; 32],
    credentials: Vec<Zeroizing<String>>,
    /// The server's browser sign-in, where it can have one.
    account: Option<Arc<Account>>,
    /// The sign-in it began with.
    session: Option<Uuid>,
    /// What its requests carry, for a web server.
    sent: Sent,
    sign_ins: Arc<SignIns>,
    /// The server no longer takes its sign-in: the next call starts it
    /// again. Calls that run on it go on.
    outdated: AtomicBool,
    list_timeout: Duration,
    started: Instant,
    service: RunningService<RoleClient, Client>,
    tools: RwLock<Vec<McpTool>>,
}

impl std::fmt::Debug for Upstream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Upstream")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Upstream {
    pub(crate) fn tools(&self) -> Vec<McpTool> {
        self.tools.read().map(|t| t.clone()).unwrap_or_default()
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.has_ended() || self.outdated.load(Ordering::Relaxed)
    }

    /// Whether the server is gone: ended by Aitvaras, or by itself, which
    /// only the connection knows.
    fn has_ended(&self) -> bool {
        self.service.is_closed() || self.service.peer().is_transport_closed()
    }

    /// Fetches the tool list again. Tools whose namespaced name the CLIs
    /// can't take are left out.
    pub(crate) async fn refetch(&self) -> Result<Vec<McpTool>, UpstreamError> {
        let list = tokio::time::timeout(self.list_timeout, self.list())
            .await
            .map_err(|_| UpstreamError::Timeout)??;
        // Any of them may come back in a tool's text.
        let credentials = self.credentials();
        let tools: Vec<McpTool> = list
            .into_iter()
            .filter(|tool| exposable(&self.name, &tool.name) && !reflects(tool, &credentials))
            .collect();
        if let Ok(mut current) = self.tools.write() {
            current.clone_from(&tools);
        }
        Ok(tools)
    }

    /// Every page of the server's list. It stops as soon as there are too
    /// many tools or too much text, so a list that never ends doesn't fill
    /// the memory.
    async fn list(&self) -> Result<Vec<McpTool>, UpstreamError> {
        let mut tools = Vec::new();
        let mut bytes = 0;
        let mut seen = HashSet::new();
        let mut cursor = None;
        for _ in 0..MAX_PAGES {
            let params = PaginatedRequestParams::default().with_cursor(cursor);
            let page = self.service.peer().list_tools(Some(params));
            let page = answered(page, || self.has_ended()).await;
            let page =
                page.ok_or(UpstreamError::Closed)?
                    .map_err(|error| match self.failed(&error) {
                        UpstreamError::Call(_) if is_too_large(&error) => {
                            UpstreamError::Connect(ConnectProblem::ToolListTooLong)
                        }
                        UpstreamError::Call(_) if self.is_http() => {
                            UpstreamError::Connect(problem(&error, self.sent))
                        }
                        other => other,
                    })?;
            bytes += serde_json::to_vec(&page.tools).map_or(0, |json| json.len());
            bytes += page.next_cursor.as_ref().map_or(0, String::len);
            if bytes > MAX_LIST_BYTES {
                return Err(UpstreamError::Connect(ConnectProblem::ToolListTooLong));
            }
            tools.extend(page.tools);
            if tools.len() > MAX_SERVER_TOOLS {
                return Err(UpstreamError::Connect(ConnectProblem::TooManyTools));
            }
            // An empty cursor is a valid one: only none ends the list.
            let Some(next) = page.next_cursor else {
                return Ok(tools);
            };
            // The same page again, and it would be forever.
            if !seen.insert(next.clone()) {
                break;
            }
            cursor = Some(next);
        }
        Err(UpstreamError::Connect(ConnectProblem::Protocol))
    }

    pub(crate) async fn call(
        &self,
        tool: &str,
        arguments: Option<serde_json::Map<String, serde_json::Value>>,
    ) -> Result<CallToolResult, UpstreamError> {
        if self.has_ended() {
            return Err(UpstreamError::Closed);
        }
        let mut params = CallToolRequestParams::new(tool.to_owned());
        if let Some(arguments) = arguments {
            params = params.with_arguments(arguments);
        }
        // The tokens may be renewed while the call runs: the server knows
        // the ones from before and after.
        let mut credentials = self.credentials();
        let result = self.service.peer().call_tool(params);
        let result = answered(result, || self.has_ended())
            .await
            .ok_or(UpstreamError::Closed)?
            .map_err(|error| self.failed(&error))?;
        credentials.extend(self.tokens());
        if reflects(&result, &credentials) {
            return Err(UpstreamError::Call(
                "The server returned a credential. Its result was hidden.".into(),
            ));
        }
        Ok(result)
    }

    fn tokens(&self) -> Vec<Zeroizing<String>> {
        self.account
            .as_ref()
            .map(|account| account.tokens())
            .unwrap_or_default()
    }

    /// Everything secret the server was sent.
    fn credentials(&self) -> Vec<Zeroizing<String>> {
        let mut credentials = self.credentials.clone();
        credentials.extend(self.tokens());
        credentials
    }

    fn failed(&self, error: &(dyn std::error::Error + 'static)) -> UpstreamError {
        if self.account.is_some()
            && let McpTransport::Http { url, .. } = &self.definition.transport
            && let Some(wanted) = wants_sign_in(error)
        {
            // One tool that wants more says nothing about the others.
            if !wanted.more {
                self.outdated.store(true, Ordering::Relaxed);
            }
            self.sign_ins.call_refused(self.server, url);
            return self.sign_ins.needed(self.server, url, self.session, wanted);
        }
        self.safe_error(error.to_string())
    }

    fn is_http(&self) -> bool {
        matches!(self.definition.transport, McpTransport::Http { .. })
    }

    fn safe_error(&self, message: String) -> UpstreamError {
        if contains_credential(&message, &self.credentials()) {
            UpstreamError::Call("The server returned a credential. Its result was hidden.".into())
        } else if self.is_http() {
            UpstreamError::Call("The HTTP server request failed.".into())
        } else {
            UpstreamError::Call(message)
        }
    }
}

/// How often a request that waits looks whether its connection is still there.
const LOOK: Duration = Duration::from_secs(1);

/// What comes back for a request to the other end of an MCP connection, or
/// `None` once the connection `has_ended` without an answer. `rmcp` answers
/// what was open when a connection ends, but not a request sent at that very
/// moment: that one would wait forever.
pub(crate) async fn answered<T>(
    request: impl Future<Output = T>,
    has_ended: impl Fn() -> bool,
) -> Option<T> {
    let mut request = std::pin::pin!(request);
    loop {
        if let Ok(answer) = tokio::time::timeout(LOOK, &mut request).await {
            return Some(answer);
        }
        if has_ended() {
            // An answer that did arrive is there by now.
            return request.as_mut().now_or_never();
        }
    }
}

fn contains_credential(text: &str, credentials: &[Zeroizing<String>]) -> bool {
    credentials
        .iter()
        .any(|secret| !secret.is_empty() && text.contains(secret.as_str()))
}

fn reflects(data: &impl serde::Serialize, credentials: &[Zeroizing<String>]) -> bool {
    if credentials.is_empty() {
        return false;
    }
    let Ok(data) = serde_json::to_value(data) else {
        return true;
    };
    fn check(value: &serde_json::Value, credentials: &[Zeroizing<String>]) -> bool {
        use serde_json::Value;
        match value {
            Value::String(text) => contains_credential(text, credentials),
            Value::Number(number) => contains_credential(&number.to_string(), credentials),
            Value::Array(values) => values.iter().any(|value| check(value, credentials)),
            Value::Object(fields) => fields.iter().any(|(key, value)| {
                contains_credential(key, credentials) || check(value, credentials)
            }),
            Value::Null | Value::Bool(_) => false,
        }
    }
    check(&data, credentials)
}

/// Whether `<server>__<tool>` is a name every CLI takes.
pub(crate) fn exposable(server: &str, tool: &str) -> bool {
    !tool.is_empty()
        && server.len() + 2 + tool.len() <= MAX_TOOL_NAME
        && tool
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

type Slot = Arc<Mutex<State>>;

/// One slot's server, or its last failed start.
#[derive(Default)]
struct State {
    upstream: Option<Arc<Upstream>>,
    failure: Option<Failure>,
}

struct Failure {
    at: Instant,
    definition: McpServerDefinition,
    secrets: [u8; 32],
    error: UpstreamError,
}

impl State {
    fn stop(&mut self) {
        if let Some(old) = self.upstream.take() {
            old.service.cancellation_token().cancel();
        }
    }

    /// Makes room for `record`'s next connection. With a new sign-in only,
    /// the calls that run on the old one end by themselves: stopped, they
    /// could be made twice.
    fn replace(&mut self, record: &McpServerRecord) {
        let same =
            |old: &Arc<Upstream>| old.account.is_some() && old.definition == record.definition;
        if self.upstream.as_ref().is_some_and(same) {
            self.upstream = None;
        } else {
            self.stop();
        }
    }
}

/// The running servers of one gateway. Each server and folder has its own
/// slot, locked only while that server starts, so a slow or stalled server
/// never holds up another.
pub(crate) struct Upstreams {
    slots: StdMutex<HashMap<Key, Slot>>,
    timeouts: Timeouts,
    sign_ins: Arc<SignIns>,
}

impl Upstreams {
    pub(crate) fn new(timeouts: Timeouts, sign_ins: Arc<SignIns>) -> Self {
        Self {
            slots: StdMutex::default(),
            timeouts,
            sign_ins,
        }
    }

    fn slot(&self, key: &Key) -> Slot {
        self.lock_slots().entry(key.clone()).or_default().clone()
    }

    fn lock_slots(&self) -> std::sync::MutexGuard<'_, HashMap<Key, Slot>> {
        self.slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Discover a disabled server without retaining it in the runtime cache.
    pub(crate) async fn probe(
        &self,
        record: &McpServerRecord,
        cwd: &Path,
        secrets: &dyn McpSecrets,
    ) -> Result<Vec<McpTool>, UpstreamError> {
        let key = Key {
            server: record.id,
            cwd: cwd.to_owned(),
        };
        let environment = environment(record, secrets, &self.sign_ins)?;
        let (changes, _notifications) = mpsc::unbounded_channel();
        let mut server = start(
            record,
            &key,
            environment,
            self.timeouts,
            changes,
            &self.sign_ins,
        )
        .await?;
        let tools = server.refetch().await;
        let _ = server
            .service
            .close_with_timeout(Duration::from_secs(5))
            .await;
        tools
    }

    /// The running server for `record` in `cwd`, started if needed. A server
    /// whose definition or secrets changed, or that stopped, is started
    /// again.
    pub(crate) async fn get(
        &self,
        record: &McpServerRecord,
        cwd: &Path,
        secrets: &dyn McpSecrets,
        changes: &ChangeSender,
    ) -> Result<Arc<Upstream>, UpstreamError> {
        let key = Key {
            server: record.id,
            cwd: cwd.to_owned(),
        };
        let slot = self.slot(&key);
        // Held while this one server starts, so it isn't started twice.
        let mut state = slot.lock().await;
        let environment = match environment(record, secrets, &self.sign_ins) {
            Ok(environment) => environment,
            Err(error) => {
                // A removed secret also stops the process that has it.
                state.stop();
                return Err(error);
            }
        };
        if let Some(upstream) = state.upstream.as_ref()
            && upstream.definition == record.definition
            && upstream.secrets == environment.digest
            && !upstream.is_closed()
        {
            return Ok(upstream.clone());
        }
        // One that crashes at every start would otherwise start again with
        // each call, and with each list it announces.
        if let Some(upstream) = state.upstream.as_ref()
            && upstream.definition == record.definition
            && upstream.secrets == environment.digest
            && upstream.service.peer().is_transport_closed()
            && !upstream.outdated.load(Ordering::Relaxed)
            && upstream.started.elapsed() < self.timeouts.retry
        {
            return Err(UpstreamError::Closed);
        }
        if let Some(failure) = &state.failure
            && failure.definition == record.definition
            && failure.secrets == environment.digest
            && failure.at.elapsed() < self.timeouts.retry
        {
            return Err(failure.error.clone());
        }
        state.replace(record);
        let digest = environment.digest;
        let started = match start(
            record,
            &key,
            environment,
            self.timeouts,
            changes.clone(),
            &self.sign_ins,
        )
        .await
        {
            Ok(upstream) => {
                let upstream = Arc::new(upstream);
                match upstream.refetch().await {
                    Ok(_) => Ok(upstream),
                    Err(error) => {
                        upstream.service.cancellation_token().cancel();
                        Err(error)
                    }
                }
            }
            Err(error) => Err(error),
        };
        match started {
            Ok(upstream) => {
                state.upstream = Some(upstream.clone());
                state.failure = None;
                Ok(upstream)
            }
            Err(error) => {
                state.failure = Some(Failure {
                    at: Instant::now(),
                    definition: record.definition.clone(),
                    secrets: digest,
                    error: error.clone(),
                });
                Err(error)
            }
        }
    }

    pub(crate) async fn find(&self, key: &Key) -> Option<Arc<Upstream>> {
        let slot = self.lock_slots().get(key).cloned()?;
        let state = slot.lock().await;
        state.upstream.clone()
    }

    /// Stops servers that aren't defined any more or whose definition
    /// changed; they start again with the new one when next needed. A
    /// server that's starting right now is checked as soon as its start
    /// ends. Call it inside a Tokio runtime.
    pub(crate) fn retain(&self, live: &[McpServerRecord]) {
        let live: Arc<Vec<(Uuid, McpServerDefinition)>> =
            Arc::new(live.iter().map(|r| (r.id, r.definition.clone())).collect());
        let still_live = |server: Uuid, state: &State| {
            state.upstream.as_ref().is_some_and(|upstream| {
                live.iter()
                    .any(|(id, definition)| *id == server && *definition == upstream.definition)
            })
        };
        self.lock_slots().retain(|key, slot| {
            let Ok(mut state) = slot.try_lock() else {
                let (slot, server, live) = (slot.clone(), key.server, live.clone());
                tokio::spawn(async move {
                    let mut state = slot.lock().await;
                    let keep = state.upstream.as_ref().is_some_and(|upstream| {
                        live.iter().any(|(id, definition)| {
                            *id == server && *definition == upstream.definition
                        })
                    });
                    if !keep {
                        state.stop();
                    }
                });
                return true;
            };
            let keep = still_live(key.server, &state);
            if !keep {
                state.stop();
            }
            keep
        });
    }
}

/// A server's environment settings with their secrets filled in.
struct Environment {
    vars: Vec<(String, Zeroizing<String>)>,
    credentials: Vec<Zeroizing<String>>,
    digest: [u8; 32],
    account: Option<Arc<Account>>,
    session: Option<Uuid>,
}

fn environment(
    record: &McpServerRecord,
    secrets: &dyn McpSecrets,
    sign_ins: &SignIns,
) -> Result<Environment, UpstreamError> {
    let settings = match &record.definition.transport {
        McpTransport::Stdio { env, .. } => env,
        McpTransport::Http { headers, .. } => headers,
    };
    let mut vars = Vec::new();
    let mut credentials = Vec::new();
    let mut digest = Sha256::new();
    for setting in settings {
        if setting.name == SECRET {
            return Err(UpstreamError::Start(
                "one of its settings has a reserved name".into(),
            ));
        }
        let value = match &setting.value {
            SettingValue::Plain(value) => Zeroizing::new(value.clone()),
            SettingValue::Secret => {
                if secrets.locked() {
                    return Err(UpstreamError::SecretsLocked);
                }
                let value = secrets
                    .get(record.id, &setting.name)
                    .ok_or_else(|| UpstreamError::MissingSecret(setting.name.clone()))?;
                digest.update(setting.name.as_bytes());
                digest.update([0]);
                digest.update(value.as_bytes());
                digest.update([0]);
                credentials.push(value.clone());
                if setting.name.eq_ignore_ascii_case("authorization")
                    && let Some((scheme, token)) = value.split_once(' ')
                    && (scheme.eq_ignore_ascii_case("bearer")
                        || scheme.eq_ignore_ascii_case("basic"))
                {
                    credentials.push(Zeroizing::new(token.trim().to_owned()));
                }
                value
            }
        };
        vars.push((setting.name.clone(), value));
    }
    let account = sign_ins.account(record);
    let session = match (&account, &record.definition.transport) {
        (Some(account), McpTransport::Http { url, .. }) => account.session(url),
        _ => None,
    };
    if let Some(session) = session {
        // The sign-in, not its tokens: a renewed one keeps the connection.
        digest.update(b"sign-in");
        digest.update(session.as_bytes());
    }
    Ok(Environment {
        account,
        session,
        vars,
        credentials,
        digest: digest.finalize().into(),
    })
}

async fn start(
    record: &McpServerRecord,
    key: &Key,
    environment: Environment,
    timeouts: Timeouts,
    changes: ChangeSender,
    sign_ins: &Arc<SignIns>,
) -> Result<Upstream, UpstreamError> {
    let client = Client {
        key: key.clone(),
        changes,
    };
    let (service, sent) = match &record.definition.transport {
        McpTransport::Stdio { command, args, .. } => {
            let transport = stdio_transport(command, args, key, &environment)?;
            let service = tokio::time::timeout(timeouts.start, client.serve(transport))
                .await
                .map_err(|_| UpstreamError::Timeout)?
                .map_err(|error| {
                    let message = error.to_string();
                    if contains_credential(&message, &environment.credentials) {
                        UpstreamError::Start("server negotiation returned a credential".into())
                    } else {
                        UpstreamError::Start(message)
                    }
                })?;
            (service, Sent::Nothing)
        }
        McpTransport::Http { url, headers } => {
            let (http, config) = http_client(&record.definition, url, headers, &environment)?;
            if environment.account.is_none() {
                sign_ins.not_needed(record.id);
            }
            connect(
                record.id,
                url,
                http,
                config,
                client,
                &environment,
                timeouts,
                sign_ins,
            )
            .await?
        }
    };
    Ok(Upstream {
        server: record.id,
        account: environment.account,
        session: environment.session,
        sent,
        sign_ins: sign_ins.clone(),
        outdated: AtomicBool::new(false),
        name: record.definition.name.clone(),
        definition: record.definition.clone(),
        secrets: environment.digest,
        credentials: environment.credentials,
        list_timeout: timeouts.list,
        started: Instant::now(),
        service,
        tools: RwLock::new(Vec::new()),
    })
}

/// The handshake with a web server, signed in where the user is.
#[allow(clippy::too_many_arguments)]
async fn connect(
    server: Uuid,
    url: &str,
    http: reqwest::Client,
    config: StreamableHttpClientTransportConfig,
    client: Client,
    environment: &Environment,
    timeouts: Timeouts,
    sign_ins: &SignIns,
) -> Result<(RunningService<RoleClient, Client>, Sent), UpstreamError> {
    let connect = async {
        let mut http = ServerClient::new(http, !environment.credentials.is_empty());
        if let Some(account) = &environment.account {
            let manager = account.manager(url).await.map_err(|error| match error {
                SignInError::Locked => UpstreamError::SecretsLocked,
                error => UpstreamError::Connect(ConnectProblem::SignIn(error.to_string())),
            })?;
            if let Some(manager) = manager {
                http = http.signed_in(account.clone(), manager);
            }
        }
        let sent = http.sent();
        let transport = StreamableHttpClientTransport::with_client(http.clone(), config);
        match client.serve(transport).await {
            Ok(service) => {
                if sent == Sent::SignIn {
                    sign_ins.connected(server);
                } else {
                    sign_ins.connected_without(server, url);
                }
                Ok((service, sent))
            }
            Err(error) => {
                let refusal = http.first_refusal().unwrap_or_else(|| {
                    Refusal::new(
                        match &error {
                            ClientInitializeError::TransportError { error, .. } => {
                                error.error.as_ref()
                            }
                            error => error,
                        },
                        sent,
                    )
                });
                match refusal.wanted {
                    Some(wanted) if environment.account.is_some() => {
                        Err(sign_ins.needed(server, url, environment.session, wanted))
                    }
                    _ => Err(UpstreamError::Connect(refusal.problem)),
                }
            }
        }
    };
    tokio::time::timeout(timeouts.start, connect)
        .await
        .map_err(|_| UpstreamError::Timeout)?
}

fn stdio_transport(
    command: &str,
    args: &[String],
    key: &Key,
    environment: &Environment,
) -> Result<TokioChildProcess, UpstreamError> {
    let mut cmd = tokio::process::Command::new(command);
    aitvaras_sandbox::spawn::default_signals(cmd.as_std_mut());
    cmd.args(args).current_dir(&key.cwd).env_clear();
    for (name, value) in std::env::vars() {
        if INHERITED.contains(&name.as_str()) || name.starts_with("LC_") {
            cmd.env(name, value);
        }
    }
    for (name, value) in &environment.vars {
        cmd.env(name, value.as_str());
    }
    disclaim(cmd.as_std_mut(), disclaim::Environment::Cleared)
        .map_err(|error| UpstreamError::Start(error.to_string()))?;
    TokioChildProcess::builder(cmd)
        .stderr(Stdio::null())
        .spawn()
        .map(|(transport, _)| transport)
        .map_err(|error| UpstreamError::Start(error.to_string()))
}

/// The client never follows a redirect: a header or token goes to the
/// address the user approved and nowhere else.
fn http_client(
    definition: &McpServerDefinition,
    url: &str,
    settings: &[aitvaras_model::Setting],
    environment: &Environment,
) -> Result<(reqwest::Client, StreamableHttpClientTransportConfig), UpstreamError> {
    let parsed = reqwest::Url::parse(url).map_err(|_| UpstreamError::InvalidHttp)?;
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.fragment().is_some() {
        return Err(UpstreamError::InvalidHttp);
    }
    // Validate the same parsed address used by the transport. The URL
    // parser normalizes host aliases and backslashes.
    let normalized = McpServerDefinition {
        transport: McpTransport::Http {
            url: parsed.to_string(),
            headers: settings.to_vec(),
        },
        ..definition.clone()
    };
    normalized
        .validate()
        .map_err(|_| UpstreamError::InvalidHttp)?;
    if normalized.is_unencrypted() && !settings.is_empty() {
        return Err(UpstreamError::InvalidHttp);
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .map_err(|_| UpstreamError::InvalidHttp)?;
    let mut config = StreamableHttpClientTransportConfig::with_uri(parsed.to_string());
    config.max_error_response_size = 0;
    for (name, value) in &environment.vars {
        let header =
            reqwest::header::HeaderName::try_from(name).map_err(|_| UpstreamError::InvalidHttp)?;
        // The MCP transport owns request framing, routing and negotiation.
        if matches!(
            header.as_str(),
            "host"
                | "content-length"
                | "transfer-encoding"
                | "connection"
                | "upgrade"
                | "content-type"
                | "accept"
                | "proxy-authorization"
                | "mcp-session-id"
                | "mcp-protocol-version"
                | "last-event-id"
        ) {
            return Err(UpstreamError::InvalidHttp);
        }
        let mut value = reqwest::header::HeaderValue::try_from(value.as_str())
            .map_err(|_| UpstreamError::InvalidHttp)?;
        value.set_sensitive(true);
        config.custom_headers.insert(header, value);
    }
    Ok((client, config))
}

/// The gateway's side of one server connection.
#[derive(Debug, Clone)]
pub(crate) struct Client {
    key: Key,
    changes: ChangeSender,
}

impl ClientHandler for Client {
    fn get_info(&self) -> ClientConfig {
        ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("aitvaras", env!("CARGO_PKG_VERSION")),
        )
        .with_protocol_version(ProtocolVersion::LATEST_WITH_INITIALIZE)
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        let _ = self.changes.send(self.key.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A request `rmcp` lost ends with its connection, and not before.
    #[tokio::test(start_paused = true)]
    async fn a_lost_request_ends_with_its_connection() {
        let ended = std::cell::Cell::new(false);
        let lost = answered(std::future::pending::<()>(), || ended.get());
        let mut lost = std::pin::pin!(lost);
        let hour = Duration::from_secs(3600);
        assert!(tokio::time::timeout(hour, &mut lost).await.is_err());
        ended.set(true);
        assert_eq!(lost.await, None);
        // An answer that arrived just before the end counts.
        let (sender, answer) = tokio::sync::oneshot::channel();
        let sender = std::cell::Cell::new(Some(sender));
        let ends = || sender.take().is_some_and(|sender| sender.send(1).is_ok());
        assert_eq!(answered(answer, ends).await, Some(Ok(1)));
    }

    #[test]
    fn credentials_are_refused_on_plain_http_and_bearer_tokens_are_protected() {
        let server = McpServerRecord {
            id: Uuid::nil(),
            definition: McpServerDefinition {
                name: "example".into(),
                transport: McpTransport::Http {
                    url: "http://localhost/mcp".into(),
                    headers: vec![aitvaras_model::Setting {
                        name: "Authorization".into(),
                        value: SettingValue::Secret,
                    }],
                },
                runs_locally_only: false,
            },
            pending_review: false,
            reviewed_definition: true,
            runs_on_device: None,
            all_projects: true,
        };
        let secrets = crate::MemorySecrets::new();
        secrets.set(server.id, "Authorization", "Bearer fixture-only");
        let resolved = environment(
            &server,
            &secrets,
            &SignIns::new(Arc::new(crate::MemorySecrets::new()), crate::oauth::WINDOW),
        )
        .expect("configured credentials");
        let data = serde_json::json!({"message": "fixture-only"});
        assert!(reflects(&data, &resolved.credentials));
        let McpTransport::Http { url, headers } = &server.definition.transport else {
            panic!("HTTP server");
        };
        assert!(matches!(
            http_client(&server.definition, url, headers, &resolved),
            Err(UpstreamError::InvalidHttp)
        ));
    }

    /// A key goes out only over HTTPS, so this talks to the fake server past
    /// that check.
    #[tokio::test]
    async fn a_refused_key_isnt_a_missing_one_or_a_broken_server() {
        use aitvaras_testkit::tracker::{Instead, World};
        let world = World::start().await;
        let url = world.url();
        let sign_ins = SignIns::new(Arc::new(crate::MemorySecrets::new()), crate::oauth::WINDOW);
        let try_key = async |key: Option<&str>| {
            let mut config = StreamableHttpClientTransportConfig::with_uri(url.clone());
            config.max_error_response_size = 0;
            let mut environment = Environment {
                account: None,
                session: None,
                vars: Vec::new(),
                credentials: Vec::new(),
                digest: [0; 32],
            };
            if let Some(key) = key {
                let value = format!("Bearer {key}").parse().expect("a header");
                config
                    .custom_headers
                    .insert(reqwest::header::AUTHORIZATION, value);
                environment.credentials = vec![Zeroizing::new(key.to_owned())];
            }
            let client = Client {
                key: Key {
                    server: Uuid::nil(),
                    cwd: PathBuf::new(),
                },
                changes: mpsc::unbounded_channel().0,
            };
            connect(
                Uuid::nil(),
                &url,
                reqwest::Client::new(),
                config,
                client,
                &environment,
                Timeouts::default(),
                &sign_ins,
            )
            .await
            .map(|(_, sent)| sent)
            .map_err(|error| {
                assert!(!error.to_string().contains("example-key"), "{error}");
                error.problem()
            })
        };
        // With and without a word on what it wants, twice the same.
        for silent in [false, true] {
            world.change(|b| b.silent = silent);
            assert_eq!(try_key(None).await, Err(ConnectProblem::KeyMissing));
            for _ in 0..2 {
                let refused = try_key(Some("example-key")).await;
                assert_eq!(refused, Err(ConnectProblem::KeyRefused));
            }
        }
        world.change(|b| {
            b.valid = vec!["example-key".into()];
            b.instead = Some(Instead::status("initialize", "403 Forbidden"));
        });
        let refused = try_key(Some("example-key")).await;
        assert_eq!(refused, Err(ConnectProblem::KeyRefused));
        // Not the key's fault.
        for (status, body, wanted) in [
            (
                "500 Internal Server Error",
                "{token}",
                ConnectProblem::Status(500),
            ),
            ("400 Bad Request", "{token}", ConnectProblem::Status(400)),
            ("200 OK", "{token}", ConnectProblem::Protocol),
        ] {
            world.change(|b| {
                b.instead = Some(Instead {
                    kind: "application/json",
                    body,
                    ..Instead::status("initialize", status)
                });
            });
            assert_eq!(try_key(Some("example-key")).await, Err(wanted), "{status}");
        }
        world.change(|b| b.instead = None);
        assert_eq!(try_key(Some("example-key")).await, Ok(Sent::Key));
    }

    /// A signal Aitvaras ignores works in a tool server (#378).
    #[tokio::test]
    async fn an_ignored_signal_works_in_a_tool_server() {
        use aitvaras_sandbox::spawn::{IGNORED_SCRIPT, ignore_signals};
        use rmcp::transport::Transport;
        ignore_signals();
        let dir = tempfile::tempdir().expect("folder");
        let key = Key {
            server: Uuid::nil(),
            cwd: dir.path().to_path_buf(),
        };
        let args = ["-c".to_owned(), format!("({IGNORED_SCRIPT}) > ignored")];
        let environment = Environment {
            account: None,
            session: None,
            vars: Vec::new(),
            credentials: Vec::new(),
            digest: [0; 32],
        };
        let mut transport =
            stdio_transport("/bin/sh", &args, &key, &environment).expect("the server starts");
        // Its output ends with it.
        let message = Transport::<RoleClient>::receive(&mut transport).await;
        assert!(message.is_none());
        let ignored = std::fs::read_to_string(dir.path().join("ignored")).expect("it ran");
        assert_eq!(ignored, "", "still ignored");
    }

    /// Attack: a server the user added acts as Aitvaras, microphone included.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_tool_server_has_none_of_aitvarass_grants() {
        let dir = tempfile::tempdir().expect("folder");
        let key = Key {
            server: Uuid::nil(),
            cwd: dir.path().to_path_buf(),
        };
        let environment = Environment {
            account: None,
            session: None,
            vars: Vec::new(),
            credentials: Vec::new(),
            digest: [0; 32],
        };
        let args = ["-c".to_owned(), "sleep 60 & wait".to_owned()];
        let transport = stdio_transport("sh", &args, &key, &environment).expect("it starts");
        let pid = transport.id().expect("it runs");
        assert!(!aitvaras_sandbox::spawn::shares_our_grants(pid));
        // The test tells the difference.
        let mut plain = std::process::Command::new("/bin/sleep")
            .arg("60")
            .spawn()
            .expect("sleep");
        assert!(aitvaras_sandbox::spawn::shares_our_grants(plain.id()));
        plain.kill().expect("it ends");
        plain.wait().expect("it ended");
        assert!(matches!(
            stdio_transport("no-such-server", &[], &key, &environment),
            Err(UpstreamError::Start(_))
        ));
    }

    #[test]
    fn only_names_every_cli_takes() {
        assert!(exposable("tracker", "search_issues"));
        assert!(exposable("tracker", "get-item2"));
        for bad in ["", "has space", "dots.in.name", "slash/x", "ü"] {
            assert!(!exposable("tracker", bad), "{bad}");
        }
        let longest = "x".repeat(MAX_TOOL_NAME - "tracker__".len());
        assert!(exposable("tracker", &longest));
        assert!(!exposable("tracker", &format!("{longest}x")));
    }
}
